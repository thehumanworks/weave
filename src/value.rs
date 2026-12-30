//! Edges hold immutable values. Clones on fan-out share their text allocation
//! or a private artifact identifier, never a mutable user-supplied pathname.
use std::{
    borrow::Cow,
    fs::File,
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
    pub deadline: Option<Instant>,
}

impl<'a> Transfer<'a> {
    pub fn new(store: &'a Store, task: &Primitive, cancel: &'a AtomicBool) -> Self {
        Self {
            store,
            cancel,
            deadline: task
                .timeout_ms()
                .map(|ms| Instant::now() + Duration::from_millis(ms)),
        }
    }

    fn ready(&self) -> Result<()> {
        ensure!(!self.cancel.load(Ordering::Relaxed), "cancelled");
        ensure!(
            self.deadline.is_none_or(|end| Instant::now() < end),
            "file transfer timed out"
        );
        Ok(())
    }

    fn chunks(
        &self,
        mut input: impl Read,
        mut accept: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<u64> {
        let mut bytes = 0;
        let mut buf = [0; CHUNK];
        loop {
            self.ready()?;
            let count = input.read(&mut buf)?;
            if count == 0 {
                self.ready()?;
                return Ok(bytes);
            }
            self.ready()?;
            accept(&buf[..count])?;
            bytes += count as u64;
        }
    }

    // A rename may change what the path points to. An open descriptor pins
    // the original file. Reject observed in-place changes instead of treating
    // a truncation as end-of-file or chasing an indefinitely growing input.
    fn capture(&self, source: &File, accept: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let before = source.metadata()?;
        let count = self.chunks(source.take(before.len().saturating_add(1)), accept)?;
        let after = source.metadata()?;
        ensure!(
            count == before.len()
                && before.len() == after.len()
                && before.modified()? == after.modified()?,
            "file changed during read. Retry with a stable file"
        );
        Ok(())
    }

    pub fn read(&self, path: &Path, format: DataType) -> Result<Value> {
        self.ready()?;
        let source = storage::open_input(path)?;
        if format.is_media() {
            let mut snapshot = self.store.create()?;
            self.capture(&source, |chunk| Ok(snapshot.write_all(chunk)?))?;
            let media = self.store.finish(snapshot, format)?;
            self.ready()?;
            Ok(Value::Media(media))
        } else {
            ensure!(
                source.metadata()?.len() <= STDOUT_LIMIT as u64,
                "text or JSON file exceeds 1 MiB"
            );
            let mut bytes = Vec::new();
            self.capture(&source, |chunk| {
                ensure!(
                    bytes.len() + chunk.len() <= STDOUT_LIMIT,
                    "text or JSON file exceeds 1 MiB"
                );
                bytes.extend_from_slice(chunk);
                Ok(())
            })?;
            Ok(String::from_utf8(bytes)
                .context("expected a UTF-8 file")?
                .into())
        }
    }

    /// A writer's result is its committed input. An operator supplies evidence,
    /// never a replacement value or a second independently stored copy.
    pub fn confirm(&self, path: &Path, expected: &Value) -> Result<()> {
        let proof = storage::open_input(path)?;
        if let Value::Media(media) = expected {
            self.store.verify(media, self.cancel)?;
        }
        let mut original = expected.reader(self.store)?;
        let mut buffer = [0; CHUNK];
        let mismatch = "evidence differs from the expected value";
        self.capture(&proof, |bytes| {
            let compare = &mut buffer[..bytes.len()];
            original.read_exact(compare).context(mismatch)?;
            ensure!(bytes == compare, mismatch);
            Ok(())
        })?;
        ensure!(original.fill_buf()?.is_empty(), mismatch);
        Ok(())
    }

    pub fn write(&self, path: &Path, overwrite: bool, value: &Value) -> Result<()> {
        self.ready()?;
        let reader = value.reader(self.store)?;
        storage::publish(
            path,
            overwrite,
            |file| {
                self.chunks(reader, |chunk| Ok(file.write_all(chunk)?))?;
                Ok(())
            },
            |dir| {
                if overwrite {
                    // Wait without holding a lock during the copy. Keep the
                    // lock across the final check, rename and directory sync.
                    loop {
                        match dir.try_lock() {
                            Ok(()) => break,
                            Err(std::fs::TryLockError::WouldBlock) => {
                                self.ready()?;
                                std::thread::sleep(Duration::from_millis(10));
                            }
                            Err(std::fs::TryLockError::Error(err)) => return Err(err.into()),
                        }
                    }
                    crate::document::guard_output(path)?;
                }
                self.ready()
            },
        )
        .with_context(|| format!("writing {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FileInput;

    #[test]
    fn truncating_an_input_cannot_publish_its_prefix() -> Result<()> {
        let file = tempfile::tempfile()?;
        file.set_len((3 * CHUNK) as u64)?;
        let task = Primitive::FileInput(FileInput {
            path: "x".into(),
            format: DataType::Video,
            timeout_ms: None,
        });
        let cancel = AtomicBool::new(false);
        let transfer = Transfer::new(&Store::NoMedia, &task, &cancel);
        assert!(transfer.deadline.is_none());
        let result = transfer.capture(&file, |_| Ok(file.set_len(10)?));
        assert!(result.unwrap_err().to_string().contains("changed"));
        Ok(())
    }
}
