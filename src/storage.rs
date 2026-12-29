//! File outputs become visible at rename. Media becomes reachable only when
//! the journal commits the descriptor returned by Store::finish.
use std::{
    fs::{self, File, Permissions},
    io::ErrorKind,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use tempfile::{Builder, NamedTempFile, TempDir};

use crate::model::DataType;

pub(crate) fn open_input(path: &Path) -> Result<File> {
    // Check the actual descriptor. A FIFO must never block waiting for a writer.
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    ensure!(
        file.metadata()?.is_file(),
        "expected a regular file at {}",
        path.display()
    );
    Ok(file)
}

fn destination_exists(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(meta) => {
            ensure!(
                meta.is_file(),
                "expected a regular file at {}",
                path.display()
            );
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn sync_staged(file: &mut NamedTempFile) -> Result<u64> {
    file.as_file().sync_all()?;
    // Both persist and keep use a name. Check that the name still identifies
    // the bytes we synced, and do not clean up somebody else's replacement.
    let synced = file.as_file().metadata()?;
    let named = file.path().symlink_metadata()?;
    if (synced.dev(), synced.ino()) != (named.dev(), named.ino()) {
        file.disable_cleanup(true);
        anyhow::bail!("staging file was replaced");
    }
    ensure!(synced.nlink() == 1, "unexpected link to staging file");
    Ok(synced.len())
}

pub(crate) fn publish(
    path: &Path,
    overwrite: bool,
    write: impl FnOnce(&mut File) -> Result<()>,
) -> Result<()> {
    publish_with_sync(path, overwrite, write, File::sync_all)
}

fn publish_with_sync(
    path: &Path,
    overwrite: bool,
    write: impl FnOnce(&mut File) -> Result<()>,
    sync_dir: impl FnOnce(&File) -> std::io::Result<()>,
) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let dir = File::open(parent)?;
    ensure!(
        !destination_exists(path)? || overwrite,
        "{} already exists",
        path.display()
    );
    let mut staged = NamedTempFile::new_in(parent)?;
    write(staged.as_file_mut())?;
    sync_staged(&mut staged)?;

    // Recheck after the potentially lengthy copy. Never follow a link or
    // truncate an inode held by another reader. Use exclusive creation for
    // absent destinations even when replacement is allowed.
    let result = if overwrite && destination_exists(path)? {
        staged.persist(path)
    } else {
        staged.persist_noclobber(path)
    };
    result
        .map_err(|e| e.error)
        .with_context(|| format!("cannot publish {}", path.display()))?;
    sync_dir(&dir).with_context(|| {
        format!(
            "{} was published but directory sync failed. Durability is uncertain",
            path.display()
        )
    })
}

const ID_LEN: usize = 24;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Media {
    pub format: DataType,
    pub bytes: u64,
    id: String,
}

impl Media {
    pub(crate) fn check(&self, expected: DataType) -> Result<()> {
        ensure!(
            self.format.is_media() && self.format == expected,
            "unexpected media format"
        );
        validate_id(&self.id)
    }
}

fn validate_id(id: &str) -> Result<()> {
    ensure!(
        id.len() == ID_LEN && id.bytes().all(|b| b.is_ascii_alphanumeric()),
        "invalid media ID"
    );
    Ok(())
}

#[derive(Debug)]
pub(crate) enum Store {
    Run(PathBuf, String),
    Temporary(TempDir),
    NoMedia,
}

impl Store {
    pub(crate) fn for_run(state_dir: &Path, run_id: &str) -> Self {
        Self::Run(state_dir.to_owned(), run_id.to_owned())
    }

    pub(crate) fn temporary() -> Result<Self> {
        Ok(Self::Temporary(
            Builder::new()
                .permissions(Permissions::from_mode(0o700))
                .tempdir()?,
        ))
    }

    fn path(&self) -> Result<PathBuf> {
        match self {
            Self::Run(state, id) => {
                ensure!(
                    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()),
                    "invalid run ID"
                );
                Ok(std::path::absolute(state)?.join(format!("{id}.media")))
            }
            Self::Temporary(temp) => Ok(temp.path().to_owned()),
            Self::NoMedia => anyhow::bail!("media store unavailable"),
        }
    }

    pub(crate) fn create(&self) -> Result<NamedTempFile> {
        let path = self.path()?;
        if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&path)
            && e.kind() != ErrorKind::AlreadyExists
        {
            return Err(e.into());
        }
        private_dir(&path)?;
        Ok(Builder::new()
            .prefix("")
            .rand_bytes(ID_LEN)
            .tempfile_in(path)?)
    }

    pub(crate) fn finish(&self, mut file: NamedTempFile, format: DataType) -> Result<Media> {
        let path = self.path()?;
        let dir = private_dir(&path)?;
        let id = file
            .path()
            .strip_prefix(&path)?
            .to_str()
            .context("invalid media ID")?
            .to_owned();
        validate_id(&id)?;
        file.as_file()
            .set_permissions(Permissions::from_mode(0o400))?;
        let bytes = sync_staged(&mut file)?;
        file.keep().map_err(|e| e.error)?;
        dir.sync_all()?;
        // A concurrent creator or a previous failed attempt could have made
        // this directory without persisting its entry.
        if let Self::Run(state, _) = self {
            File::open(state)?.sync_all()?;
        }
        Ok(Media { format, bytes, id })
    }

    pub(crate) fn open(&self, media: &Media) -> Result<File> {
        validate_id(&media.id)?;
        let path = self.path()?;
        private_dir(&path)?;
        let file = open_input(&path.join(&media.id))?;
        let meta = file.metadata()?;
        ensure!(
            meta.uid() == unsafe { libc::geteuid() }
                && meta.nlink() == 1
                && meta.mode() & 0o7777 == 0o400,
            "expected a private read-only media file"
        );
        ensure!(meta.len() == media.bytes, "media file size changed");
        Ok(file)
    }

    /// Only after deleting the journal references, under the run lock.
    pub(crate) fn remove(&self) -> Result<()> {
        let path = self.path()?;
        if matches!(path.symlink_metadata(), Err(e) if e.kind() == ErrorKind::NotFound) {
            return Ok(());
        }
        private_dir(&path)?;
        fs::remove_dir_all(path)?;
        if let Self::Run(state, _) = self {
            File::open(state)?.sync_all()?;
        }
        Ok(())
    }
}

fn private_dir(path: &Path) -> Result<File> {
    let dir = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
        .with_context(|| format!("cannot open media directory {}", path.display()))?;
    let meta = dir.metadata()?;
    ensure!(
        meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o777 == 0o700,
        "expected a private media directory owned by you with mode 0700"
    );
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        ffi::CString,
        io::{Read, Write},
        os::unix::fs::symlink,
        sync::Barrier,
        thread,
    };

    #[test]
    fn concurrent_creators_publish_one_complete_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("out");
        let staged = Barrier::new(2);
        let compete = |bytes: &[u8]| {
            publish(&path, false, |f| {
                f.write_all(bytes)?;
                staged.wait();
                Ok(())
            })
        };
        let (left, right) = thread::scope(|s| {
            let left = s.spawn(|| compete(b"first"));
            let right = compete(b"second");
            (left.join().unwrap(), right)
        });
        assert_ne!(left.is_ok(), right.is_ok());
        assert_eq!(
            fs::read_to_string(&path)?,
            if left.is_ok() { "first" } else { "second" }
        );
        assert_eq!(path.metadata()?.mode() & 0o777, 0o600);
        assert_eq!(dir.path().read_dir()?.count(), 1);
        Ok(())
    }

    #[test]
    fn failures_before_and_after_publication_are_distinct() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("out");
        fs::write(&path, b"old")?;
        let mut reader = open_input(&path)?;
        assert!(publish(&path, false, |_| panic!()).is_err());
        assert!(
            publish(&path, true, |f| {
                f.write_all(b"partial")?;
                anyhow::bail!("cancelled")
            })
            .is_err()
        );
        assert_eq!(fs::read(&path)?, b"old");
        let error = publish_with_sync(
            &path,
            true,
            |f| {
                f.write_all(b"new")?;
                Ok(())
            },
            |_| Err(std::io::Error::other("sync failed")),
        )
        .unwrap_err();
        assert!(error.to_string().contains("was published"));
        assert_eq!(fs::read(&path)?, b"new");
        let mut old = String::new();
        reader.read_to_string(&mut old)?;
        assert_eq!(old, "old");
        assert_eq!(dir.path().read_dir()?.count(), 1);
        Ok(())
    }

    #[test]
    fn refuses_links_directories_and_fifos() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let link = dir.path().join("link");
        let fifo = dir.path().join("fifo");
        let target = dir.path().join("target");
        fs::write(&target, b"keep")?;
        assert!(
            publish(&link, true, |_| {
                symlink(&target, &link)?;
                Ok(())
            })
            .is_err()
        );
        let name = CString::new(fifo.as_os_str().as_encoded_bytes())?;
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        for item in [dir.path(), &link, &fifo] {
            assert!(open_input(item).is_err());
            assert!(publish(item, true, |_| panic!()).is_err());
        }
        assert!(link.is_symlink());
        assert_eq!(fs::read(target)?, b"keep");
        Ok(())
    }

    #[test]
    fn concurrent_snapshots_survive_reopen_until_forgotten() -> Result<()> {
        let state = tempfile::tempdir()?;
        let store = Store::for_run(state.path(), "0123456789abcdef");
        let dir = store.path()?;
        assert!(!dir.exists());
        let snapshots = thread::scope(|scope| {
            let writes: Vec<_> = (0..8)
                .map(|byte| {
                    let store = &store;
                    scope.spawn(move || {
                        let mut file = store.create()?;
                        file.write_all(&[byte])?;
                        store.finish(file, DataType::Video)
                    })
                })
                .collect();
            writes
                .into_iter()
                .map(|w| w.join().unwrap())
                .collect::<Result<Vec<_>>>()
        })?;
        drop(store);
        let store = Store::for_run(state.path(), "0123456789abcdef");
        for (index, media) in snapshots.iter().enumerate() {
            let saved = serde_json::to_vec(media)?;
            let mut file = store.open(&serde_json::from_slice(&saved)?)?;
            let mut buf = [0];
            file.read_exact(&mut buf)?;
            assert_eq!(buf[0] as usize, index);
            assert_eq!(media.bytes, 1);
        }
        store.remove()?;
        store.remove()?;
        assert!(!dir.exists());
        assert!(store.open(&snapshots[0]).is_err());
        assert!(!dir.exists());
        Ok(())
    }

    #[test]
    fn checks_descriptor_and_private_file_on_every_open() -> Result<()> {
        let store = Store::temporary()?;
        let dir = store.path()?;
        let mut file = store.create()?;
        file.write_all(b"original")?;
        let path = file.path().to_owned();
        let media = store.finish(file, DataType::Video)?;
        store.open(&media)?;
        for id in [
            "",
            "..",
            "../forged",
            "/tmp/other",
            "aaaaaaaaaaaaaaaaaaaaaaa/",
        ] {
            let bad = Media {
                id: id.into(),
                ..media.clone()
            };
            assert!(
                store
                    .open(&bad)
                    .unwrap_err()
                    .to_string()
                    .contains("invalid media ID")
            );
        }
        fs::set_permissions(&path, Permissions::from_mode(0o600))?;
        assert!(store.open(&media).is_err());
        fs::write(&path, b"short")?;
        fs::set_permissions(&path, Permissions::from_mode(0o400))?;
        assert!(
            store
                .open(&media)
                .unwrap_err()
                .to_string()
                .contains("size changed")
        );
        let old = dir.join("old");
        fs::rename(&path, &old)?;
        assert!(store.open(&media).is_err());
        symlink(old, &path)?;
        assert!(store.open(&media).is_err());
        drop(store);
        assert!(!dir.exists());
        Ok(())
    }

    #[test]
    fn missing_or_replaced_staging_file_never_yields_a_descriptor() -> Result<()> {
        let store = Store::temporary()?;
        let file = store.create()?;
        fs::remove_file(file.path())?;
        assert!(store.finish(file, DataType::Video).is_err());
        let file = store.create()?;
        fs::rename(file.path(), store.path()?.join("previous"))?;
        let replacement = file.path().to_owned();
        fs::write(&replacement, b"other")?;
        assert!(store.finish(file, DataType::Video).is_err());
        assert_eq!(fs::read(replacement)?, b"other");
        Ok(())
    }

    #[test]
    fn rejects_unsafe_store_paths_before_creating_or_removing_files() -> Result<()> {
        let state = tempfile::tempdir()?;
        let valid = Store::for_run(state.path(), "0123456789abcdef");
        let alias = Store::for_run(state.path(), "fedcba9876543210");
        let traversal = Store::for_run(state.path(), "../other");
        let media = valid.finish(valid.create()?, DataType::Video)?;
        symlink(valid.path()?, alias.path()?)?;
        for store in [&traversal, &alias] {
            assert!(store.create().is_err());
            assert!(store.open(&media).is_err());
            assert!(store.remove().is_err());
        }
        valid.open(&media)?;
        fs::set_permissions(valid.path()?, Permissions::from_mode(0o755))?;
        assert!(valid.open(&media).is_err());
        assert!(valid.create().is_err());
        assert!(valid.remove().is_err());
        Ok(())
    }
}
