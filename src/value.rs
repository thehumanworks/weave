//! Edges hold immutable values. Clones on fan-out share their text allocation
//! or a private artifact identifier, never a mutable user-supplied pathname.
use std::{
    borrow::Cow,
    io::{self, BufRead, BufReader, Read, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

pub use crate::storage::Media;
use crate::{
    model::{DataType, Primitive},
    process::STDOUT_LIMIT,
    storage::{self, Store},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    /// Text and JSON keep the original journal and report representation.
    Text(Arc<str>),
    Media(Media),
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Self::Text(value.into())
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Self::Text(value.into())
    }
}

impl Value {
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Media(_) => None,
        }
    }

    pub fn display(&self) -> Cow<'_, str> {
        match self {
            Self::Text(s) => Cow::Borrowed(s),
            Self::Media(m) => format!("{} · {} bytes", m.format.name(), m.bytes).into(),
        }
    }

    pub(crate) fn reader<'a>(&'a self, store: &Store) -> Result<Box<dyn BufRead + 'a>> {
        Ok(match self {
            Self::Text(s) => Box::new(s.as_bytes()),
            Self::Media(m) => Box::new(BufReader::with_capacity(
                CHUNK,
                store.open(m).context(
                    "cannot read the saved media. Restore the artifact or start a fresh run",
                )?,
            )),
        })
    }
}

const CHUNK: usize = 64 * 1024;

/// A sequence of raw values holds at most one open file, even if the same
/// reference occurs thousands of times in a template.
pub(crate) fn streams<'a>(
    parts: Vec<&'a Value>,
    store: &'a Store,
) -> Result<Box<dyn BufRead + 'a>> {
    if let [one] = &parts[..] {
        return one.reader(store);
    }
    struct Chain<'a> {
        parts: std::vec::IntoIter<&'a Value>,
        current: Option<Box<dyn BufRead + 'a>>,
        store: &'a Store,
    }
    impl Read for Chain<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            loop {
                if let Some(part) = &mut self.current {
                    let count = part.read(buf)?;
                    if count > 0 {
                        return Ok(count);
                    }
                }
                let Some(next) = self.parts.next() else {
                    return Ok(0);
                };
                self.current = Some(next.reader(self.store).map_err(io::Error::other)?);
            }
        }
    }
    Ok(Box::new(BufReader::with_capacity(
        CHUNK,
        Chain {
            parts: parts.into_iter(),
            current: None,
            store,
        },
    )))
}

/// Regular-file operations are cooperative between chunks. A published file
/// remains evidence even when cancellation races its final directory sync.
pub(crate) struct Transfer<'a> {
    pub store: &'a Store,
    pub cancel: &'a AtomicBool,
    pub deadline: Instant,
}

impl<'a> Transfer<'a> {
    pub fn new(store: &'a Store, task: &Primitive, cancel: &'a AtomicBool) -> Self {
        Self {
            store,
            cancel,
            deadline: Instant::now() + Duration::from_millis(task.timeout_ms()),
        }
    }

    fn ready(&self) -> Result<()> {
        ensure!(!self.cancel.load(Ordering::Relaxed), "cancelled");
        ensure!(Instant::now() < self.deadline, "file transfer timed out");
        Ok(())
    }

    fn copy(&self, mut input: impl Read, mut output: impl Write) -> Result<()> {
        let mut buf = [0; CHUNK];
        loop {
            self.ready()?;
            let count = input.read(&mut buf)?;
            if count == 0 {
                return self.ready();
            }
            output.write_all(&buf[..count])?;
        }
    }

    pub fn read(&self, path: &Path, format: DataType) -> Result<Value> {
        self.ready()?;
        let source = storage::open_input(path)?;
        if format.is_media() {
            let mut snapshot = self.store.create()?;
            self.copy(source, &mut snapshot)?;
            Ok(Value::Media(self.store.finish(snapshot, format)?))
        } else {
            let mut bytes = Vec::new();
            self.copy(source.take(STDOUT_LIMIT as u64 + 1), &mut bytes)?;
            ensure!(
                bytes.len() <= STDOUT_LIMIT,
                "text or JSON file exceeds 1 MiB"
            );
            Ok(String::from_utf8(bytes)
                .context("expected a UTF-8 file")?
                .into())
        }
    }

    pub fn write(&self, path: &Path, overwrite: bool, value: &Value) -> Result<()> {
        self.ready()?;
        let reader = value.reader(self.store)?;
        storage::publish(path, overwrite, |file| self.copy(reader, file))
            .with_context(|| format!("writing {}", path.display()))
    }
}
