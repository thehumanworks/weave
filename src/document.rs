//! Workflow JSON and optimistic, atomic saves. Opening never writes or lays out a draft.
use std::collections::HashSet;
use std::fmt;
use std::fs::{File, Permissions};
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{self, AtFlags, CWD, Mode, OFlags, RenameFlags};
use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use tempfile::NamedTempFile;

use crate::model::{Workflow, WorkflowFields};

const MAX_BYTES: usize = 8 * 1024 * 1024;

fn check_size(bytes: &[u8]) -> Result<()> {
    ensure!(bytes.len() <= MAX_BYTES, "workflow exceeds 8 MiB");
    Ok(())
}

fn check_object(bytes: &[u8]) -> Result<()> {
    check_size(bytes)?;
    // Check JSON structure before Serde can collapse duplicate map keys or accept
    // positional structs. Keep the original input for line numbers in typed errors.
    Check::Fields.object(bytes)
}

pub fn parse_ports(bytes: &[u8]) -> Result<crate::model::Ports> {
    check_object(bytes)?;
    Ok(serde_json::from_slice(bytes)?)
}

pub fn parse(bytes: &[u8]) -> Result<Workflow> {
    check_object(bytes)?;
    let workflow = WorkflowFields::deserialize(&mut serde_json::Deserializer::from_slice(bytes))?;
    workflow.check_version()?;
    Ok(workflow)
}

/// Saved runs retain the original source path. A document may since have
/// moved to a writer's destination, even without a Recent entry or extension.
/// Check at preflight and again under the document writer lock at publication.
pub(crate) fn guard_output(path: &Path) -> Result<()> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    if meta.is_file()
        && meta.len() <= MAX_BYTES as u64
        && let Some((bytes, _)) = read_file(CWD, path)?
    {
        ensure!(
            parse(&bytes).is_err(),
            "would overwrite the workflow at {path:?}"
        );
    }
    Ok(())
}

pub fn encode(workflow: &Workflow) -> Result<Vec<u8>> {
    workflow.check_version()?;
    let mut bytes = serde_json::to_vec_pretty(workflow)?;
    if bytes.len() >= MAX_BYTES {
        // Valid compact input can be larger than the limit once indented.
        bytes.clear();
        serde_json::to_writer(&mut bytes, workflow)?;
    }
    check_size(&bytes)?;
    if bytes.len() < MAX_BYTES {
        bytes.push(b'\n');
    }
    Ok(bytes)
}

#[derive(Debug)]
pub struct Document {
    pub workflow: Workflow,
    path: PathBuf,
    // None means the destination must still be absent. Even a formatting change counts.
    original: Option<Vec<u8>>,
}

impl Document {
    pub fn open(path: &Path) -> Result<Self> {
        let (bytes, _) = read_file(CWD, path)
            .with_context(|| format!("cannot read {}", path.display()))?
            .with_context(|| format!("{} does not exist", path.display()))?;
        let workflow =
            parse(&bytes).with_context(|| format!("invalid workflow {}", path.display()))?;
        Ok(Self {
            workflow,
            path: path.into(),
            original: Some(bytes),
        })
    }

    pub fn create(path: &Path, workflow: Workflow) -> Self {
        Self {
            workflow,
            path: path.into(),
            original: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// True once opened or published, even if directory sync failed.
    pub fn is_published(&self) -> bool {
        self.original.is_some()
    }

    /// Only replace the file with a document that the editor can reopen.
    /// Open inputs are allowed so intermediate sketches can be shared.
    pub fn save(&mut self) -> Result<()> {
        self.save_with_sync(File::sync_all)
    }

    /// Move the saved revision. Keep any unsaved edits and the original
    /// comparison bytes. A changed path means publication succeeded, even
    /// when durability could not be confirmed.
    pub fn rename_to(&mut self, path: &Path) -> Result<()> {
        self.change_name(Some(path), File::sync_all)
    }

    /// Remove the reviewed revision and reset to an unpublished blank draft.
    /// Check is_published after a sync error before updating the editor.
    pub fn delete(&mut self) -> Result<()> {
        self.change_name(None, File::sync_all)
    }

    fn change_name(
        &mut self,
        target: Option<&Path>,
        sync: impl Fn(&File) -> io::Result<()>,
    ) -> Result<()> {
        let original = self
            .original
            .as_deref()
            .context("Save the workflow first")?;
        let source = open_parent(&self.path)?;
        let name = filename(&self.path)?;
        let other = lock_parents(&source, target)?;
        ensure!(
            read_file(&source, name)?.is_some_and(|(data, _)| data == original),
            "File changed or missing. Reload or save a copy"
        );
        let warning = if let Some(path) = target {
            let to = other.as_ref().unwrap_or(&source);
            let new = filename(path)?;
            // Some systems treat two links to the same inode as a successful
            // no-op. Reject occupied names, including aliases, up front.
            match fs::statat(to, new, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(_) => bail!("Destination already exists"),
                Err(rustix::io::Errno::NOENT) => (),
                Err(err) => return Err(io::Error::from(err).into()),
            }
            match fs::renameat_with(&source, name, to, new, RenameFlags::NOREPLACE) {
                Ok(()) => (),
                Err(rustix::io::Errno::XDEV) => bail!("Different filesystem. Use Duplicate"),
                Err(err) => return Err(io::Error::from(err).into()),
            }
            self.path = path.into();
            "Renamed but directory sync failed. Durability is uncertain"
        } else {
            fs::unlinkat(&source, name, AtFlags::empty()).map_err(io::Error::from)?;
            self.original = None;
            self.workflow = Workflow::default();
            "Deleted but directory sync failed. Durability is uncertain"
        };
        // Commit the new name before flushing removal from the old parent.
        // Never switch the editor back to a name which has already vanished.
        if let Some(dir) = &other {
            sync(dir).context(warning)?;
        }
        sync(&source).context(warning)
    }

    fn save_with_sync(&mut self, sync: impl Fn(&File) -> io::Result<()>) -> Result<()> {
        self.workflow.draft()?;
        let bytes = encode(&self.workflow)?;
        let dir = replace(&self.path, self.original.as_deref(), &bytes, &sync)
            .with_context(|| format!("cannot save {}", self.path.display()))?;
        // The new bytes are visible. Retry against them even if the directory
        // flush fails. Keep the writer lock through that flush.
        self.original = Some(bytes);
        sync(&dir).with_context(|| {
            format!(
                "File published but directory sync failed. Save {} again to confirm durability",
                self.path.display()
            )
        })
    }
}

fn filename(path: &Path) -> Result<&Path> {
    let name = path.file_name().context("Enter a file name")?;
    // Path::file_name strips a trailing slash and '/.'. Never silently
    // reinterpret a directory request as a file operation.
    let raw = path.as_os_str().as_encoded_bytes();
    ensure!(
        !raw.ends_with(b"/") && !raw.ends_with(b"/."),
        "Enter a file name"
    );
    Ok(name.as_ref())
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn open_parent(path: &Path) -> Result<File> {
    if let Some(state) = crate::storage::state_dir().filter(|p| p.is_dir()) {
        crate::plan::check_outside_state(path, &state)?;
    }
    Ok(File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY)
        .open(parent(path))?)
}

// One lock per distinct directory, even when the paths use different
// aliases. Opposing moves take the same two locks in the same order.
fn lock_parents(source: &File, target: Option<&Path>) -> Result<Option<File>> {
    let Some(target) = target else {
        source.lock()?;
        return Ok(None);
    };
    let destination = open_parent(target)?;
    let identity = |f: &File| -> io::Result<_> {
        let m = f.metadata()?;
        Ok((m.dev(), m.ino()))
    };
    let a = identity(source)?;
    let b = identity(&destination)?;
    if b < a {
        destination.lock()?;
    }
    source.lock()?;
    if a < b {
        destination.lock()?;
    }
    Ok((a != b).then_some(destination))
}

fn read_file(dir: impl AsFd, path: &Path) -> Result<Option<(Vec<u8>, Permissions)>> {
    // Don't follow a link that rename would replace, or block on a FIFO.
    let flags =
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY;
    let file = match fs::openat(dir, path, flags, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(rustix::io::Errno::LOOP) => bail!("refusing a symbolic link"),
        Err(e) => return Err(io::Error::from(e).into()),
    };
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "expected a regular file");
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    check_size(&bytes)?;
    Ok(Some((bytes, metadata.permissions())))
}

fn replace(
    path: &Path,
    original: Option<&[u8]>,
    bytes: &[u8],
    sync: impl FnOnce(&File) -> io::Result<()>,
) -> Result<File> {
    // The directory stays put across renames. Writers must take this same advisory
    // lock for the comparison and replacement to be atomic with respect to each other.
    let dir = open_parent(path)?;
    dir.lock()?;
    let current = read_file(&dir, filename(path)?)?;
    ensure!(
        current.as_ref().map(|(data, _)| data.as_slice()) == original,
        "save conflict: file changed on disk, reload before saving"
    );

    let mut temp = NamedTempFile::new_in(parent(path))?;
    temp.write_all(bytes)?;
    if let Some((_, permissions)) = current {
        temp.as_file().set_permissions(permissions)?;
    }
    sync(temp.as_file())?;
    let result = if original.is_some() {
        temp.persist(path)
    } else {
        temp.persist_noclobber(path)
    };
    // Drop the temporary file now, even if the caller retains the error.
    result.map_err(|e| e.error)?;
    Ok(dir)
}

enum Shape {
    Object,
    Array,
    Scalar,
}

#[derive(Clone, Copy, PartialEq)]
enum Check {
    Fields,
    Definitions,
    Literal,
}

impl<'de> DeserializeSeed<'de> for Check {
    type Value = Shape;
    fn deserialize<D: Deserializer<'de>>(self, reader: D) -> Result<Shape, D::Error> {
        reader.deserialize_any(self)
    }
}

impl Check {
    fn object(self, bytes: &[u8]) -> Result<()> {
        let mut de = serde_json::Deserializer::from_slice(bytes);
        ensure!(
            matches!(self.deserialize(&mut de)?, Shape::Object),
            "expected a JSON object"
        );
        de.end()?;
        Ok(())
    }
}

/// Check untrusted runtime JSON without collapsing duplicate object keys.
pub fn check_json(s: &str) -> Result<()> {
    let mut de = serde_json::Deserializer::from_str(s);
    Check::Literal.deserialize(&mut de)?;
    de.end()?;
    Ok(())
}

pub(crate) fn check_literal(s: &str) -> Result<()> {
    Check::Literal.object(s.as_bytes())
}

impl<'de> Visitor<'de> for Check {
    type Value = Shape;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON with unique object keys")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Shape, M::Error> {
        let mut keys = HashSet::new();

        while let Some(key) = map.next_key::<String>()? {
            let list = matches!(key.as_str(), "nodes" | "edges" | "arms" | "loops");
            let child = match (self, key.as_str()) {
                // RawValue rejects this key in first position. Keep acceptance
                // independent of how another editor orders the object's keys.
                (Check::Literal, "$serde_json::private::RawValue") => {
                    return Err(M::Error::custom(
                        "reserved JSON key $serde_json::private::RawValue",
                    ));
                }
                (Check::Literal, _) => Some(Check::Literal),
                (Check::Fields, "definitions") => Some(Check::Definitions),
                (Check::Fields, "value" | "output_example") => None,
                _ => Some(Check::Fields),
            };
            if let Some(key) = keys.replace(key) {
                return Err(M::Error::custom(format!("duplicate key {key:?}")));
            }
            let Some(child) = child else {
                // JsonObject checks its own keys and depth independently of the
                // enclosing package. Other fields named "value" require strings.
                map.next_value::<serde::de::IgnoredAny>()?;
                continue;
            };
            let value = map.next_value_seed(child)?;
            if self != Check::Literal && matches!(value, Shape::Array) && !list {
                return Err(M::Error::custom(
                    "only nodes, edges, loops and arms take arrays",
                ));
            }
        }
        Ok(Shape::Object)
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Shape, S::Error> {
        while let Some(item) = seq.next_element_seed(self)? {
            if self != Check::Literal && !matches!(item, Shape::Object) {
                return Err(S::Error::custom(
                    "nodes, edges, loops and arms must contain objects",
                ));
            }
        }
        Ok(Shape::Array)
    }

    fn visit_unit<E>(self) -> Result<Shape, E> {
        Ok(Shape::Scalar)
    }
    fn visit_bool<E>(self, _: bool) -> Result<Shape, E> {
        Ok(Shape::Scalar)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Shape, E> {
        Ok(Shape::Scalar)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Shape, E> {
        Ok(Shape::Scalar)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Shape, E> {
        Ok(Shape::Scalar)
    }
    fn visit_str<E>(self, _: &str) -> Result<Shape, E> {
        Ok(Shape::Scalar)
    }
}

#[cfg(test)]
#[test]
fn sync_errors_preserve_the_revision_visible_to_other_writers() -> Result<()> {
    use std::fs::{self, TryLockError};

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("flow.json");
    let mut doc = Document::create(&path, Workflow::default());
    for schema in ["first", "second"] {
        doc.workflow.schema = Some(schema.into());
        let before = doc.original.clone();
        let fail = || io::Error::from_raw_os_error(libc::EIO);
        let err = doc
            .save_with_sync(|file| {
                assert!(file.metadata()?.is_file());
                Err(fail())
            })
            .unwrap_err();
        assert!(err.to_string().contains("cannot save"));
        assert_eq!(doc.original, before);
        assert_eq!(fs::read(&path).ok(), before);
        assert_eq!(
            fs::read_dir(dir.path())?.count(),
            usize::from(before.is_some())
        );

        let err = doc
            .save_with_sync(|file| {
                if file.metadata()?.is_file() {
                    return file.sync_all();
                }
                assert!(matches!(
                    File::open(dir.path())?.try_lock(),
                    Err(TryLockError::WouldBlock)
                ));
                Err(fail())
            })
            .unwrap_err();
        assert!(err.to_string().contains("directory sync failed"));
        assert!(doc.is_published());
        assert_eq!(Document::open(&path)?.workflow, doc.workflow);
        doc.save()?;
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn name_change_follows_publication_even_if_directory_sync_fails() -> Result<()> {
    use std::{cell::Cell, fs::TryLockError};
    let root = tempfile::tempdir()?;
    let old = root.path().join("old");
    let to = tempfile::tempdir_in(root.path())?;
    let new = to.path().join("new");
    for fail_at in [1, 2] {
        let mut doc = Document::create(&old, Workflow::default());
        doc.save()?;
        doc.workflow.schema = Some("dirty".into());
        let calls = Cell::new(0);
        let err = doc
            .change_name(Some(&new), |dir| {
                calls.set(calls.get() + 1);
                let expected = if calls.get() == 1 {
                    to.path()
                } else {
                    root.path()
                };
                assert_eq!(dir.metadata()?.ino(), expected.metadata()?.ino());
                for p in [root.path(), to.path()] {
                    assert!(matches!(
                        File::open(p)?.try_lock(),
                        Err(TryLockError::WouldBlock)
                    ));
                }
                assert!(!old.exists() && new.exists());
                if calls.get() == fail_at {
                    return Err(io::Error::from_raw_os_error(libc::EIO));
                }
                dir.sync_all()
            })
            .unwrap_err();
        assert!(err.to_string().contains("Renamed"));
        assert_eq!(calls.get(), fail_at);
        assert_eq!(doc.path(), new);
        assert!(doc.is_published());
        assert_eq!(doc.workflow.schema.as_deref(), Some("dirty"));
        doc.save()?;
        assert_eq!(Document::open(&new)?.workflow, doc.workflow);
        let err = doc
            .change_name(None, |_| {
                assert!(!new.exists());
                assert!(matches!(
                    File::open(to.path())?.try_lock(),
                    Err(TryLockError::WouldBlock)
                ));
                Err(io::Error::from_raw_os_error(libc::EIO))
            })
            .unwrap_err();
        assert!(err.to_string().contains("Deleted"));
        assert!(!doc.is_published());
        assert_eq!(doc.workflow, Workflow::default());
        std::fs::write(&new, "another writer")?;
        assert!(doc.delete().is_err());
        assert!(doc.save().is_err());
        assert_eq!(std::fs::read(&new)?, b"another writer");
        std::fs::remove_file(&new)?;
    }
    Ok(())
}
