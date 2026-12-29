//! Workflow JSON and optimistic, atomic saves. Opening never writes or lays out a draft.
use std::collections::HashSet;
use std::fmt;
use std::fs::{File, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use tempfile::NamedTempFile;

use crate::model::Workflow;

const MAX_BYTES: usize = 8 * 1024 * 1024;

fn check_size(bytes: &[u8]) -> Result<()> {
    ensure!(bytes.len() <= MAX_BYTES, "workflow exceeds 8 MiB");
    Ok(())
}

pub fn parse(bytes: &[u8]) -> Result<Workflow> {
    check_size(bytes)?;
    // Check JSON structure before Serde can collapse duplicate map keys or accept
    // positional structs. Keep the original input for line numbers in typed errors.
    ensure!(
        matches!(serde_json::from_slice::<Shape>(bytes)?, Shape::Object),
        "expected a workflow object"
    );
    let workflow: Workflow = serde_json::from_slice(bytes)?;
    workflow.check_version()?;
    Ok(workflow)
}

pub fn encode(workflow: &Workflow) -> Result<Vec<u8>> {
    workflow.check_version()?;
    let mut bytes = serde_json::to_vec_pretty(workflow)?;
    bytes.push(b'\n');
    check_size(&bytes)?;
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
        let (bytes, _) = read_file(path)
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

    pub fn save(&mut self) -> Result<()> {
        let bytes = encode(&self.workflow)?;
        replace(&self.path, self.original.as_deref(), &bytes)
            .with_context(|| format!("cannot save {}", self.path.display()))?;
        self.original = Some(bytes);
        Ok(())
    }
}

fn read_file(path: &Path) -> Result<Option<(Vec<u8>, Permissions)>> {
    // Don't follow a link that rename would replace, or block on a FIFO.
    let file = match File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => bail!("refusing a symbolic link"),
        Err(e) => return Err(e.into()),
    };
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "expected a regular file");
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    check_size(&bytes)?;
    Ok(Some((bytes, metadata.permissions())))
}

fn replace(path: &Path, original: Option<&[u8]>, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    // The directory stays put across renames. Writers must take this same advisory
    // lock for the comparison and replacement to be atomic with respect to each other.
    let dir = File::open(parent)?;
    dir.lock()?;
    let current = read_file(path)?;
    ensure!(
        current.as_ref().map(|(data, _)| data.as_slice()) == original,
        "save conflict: file changed on disk, reload before saving"
    );

    let mut temp = NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    if let Some((_, permissions)) = current {
        temp.as_file().set_permissions(permissions)?;
    }
    temp.as_file().sync_all()?;
    let result = if original.is_some() {
        temp.persist(path)
    } else {
        temp.persist_noclobber(path)
    };
    // Drop the temporary file now, even if the caller retains the error.
    result.map_err(|e| e.error)?;
    Ok(())
}

enum Shape {
    Object,
    Array,
    Null,
    Scalar,
}

impl<'de> Deserialize<'de> for Shape {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(Self::Scalar)
    }
}

impl<'de> Visitor<'de> for Shape {
    type Value = Self;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON with unique object keys")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self, M::Error> {
        let mut keys = HashSet::new();
        let mut lone_null = false;
        while let Some(key) = map.next_key::<String>()? {
            let list = matches!(key.as_str(), "nodes" | "edges");
            if let Some(key) = keys.replace(key) {
                return Err(M::Error::custom(format!("duplicate key {key:?}")));
            }
            let value = map.next_value::<Self>()?;
            if matches!(value, Self::Array) && !list {
                return Err(M::Error::custom("only nodes and edges take arrays"));
            }
            lone_null = keys.len() == 1 && matches!(value, Self::Null);
        }
        // No workflow record consists of a lone null field. Serde would otherwise
        // accept a unit enum such as {"text":null} in place of the string "text".
        if lone_null {
            return Err(M::Error::custom(
                "an object cannot contain only a null field. Write data types as strings",
            ));
        }
        Ok(Self::Object)
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Self, S::Error> {
        while let Some(item) = seq.next_element::<Self>()? {
            if !matches!(item, Self::Object) {
                return Err(S::Error::custom("nodes and edges must contain objects"));
            }
        }
        Ok(Self::Array)
    }

    fn visit_unit<E>(self) -> Result<Self, E> {
        Ok(Self::Null)
    }
    fn visit_bool<E>(self, _: bool) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_str<E>(self, _: &str) -> Result<Self, E> {
        Ok(self)
    }
}
