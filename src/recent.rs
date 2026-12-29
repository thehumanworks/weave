//! Private editor shortcuts. File operations and run history never depend on them.
use std::{
    ffi::OsString,
    fs::{File, TryLockError},
    io::{ErrorKind, Read, Write},
    os::unix::{ffi::OsStringExt, fs::MetadataExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::storage;

const LIMIT: usize = 32;
const MAX_BYTES: usize = 1024 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Index {
    weave_recent_v1: Vec<Name>,
}

// Keep ordinary paths readable without making non-UTF-8 names lossy.
#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum Name {
    Text(String),
    Bytes(Vec<u8>),
}

/// Most recently opened first. Missing files stay listed until removed.
pub fn list() -> Result<Vec<PathBuf>> {
    let (path, _guard) = locked_index()?;
    Ok(read(&path)?.unwrap_or_default())
}

/// Record a successful open or publication. Only Rename supplies a previous name.
pub fn record(path: &Path, previous: Option<&Path>) -> Result<()> {
    ensure!(
        path.file_name().is_some() && !path.as_os_str().as_encoded_bytes().contains(&0),
        "invalid recent path"
    );
    update(Some(storage::workflow_path(path)?), previous)
}

/// Forget a shortcut without touching the workflow or any saved run.
pub fn remove(path: &Path) -> Result<()> {
    update(None, Some(path))
}

fn locked_index() -> Result<(PathBuf, File)> {
    let state = storage::state_dir().context("set WEAVE_STATE_DIR or HOME")?;
    let (dir, guard) = storage::private_state(&state)?;
    // Concurrent editor saves serialize, but a stalled journal initializer
    // must not freeze the editor after an already successful operation.
    let start = Instant::now();
    loop {
        match guard.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) if start.elapsed() < Duration::from_secs(1) => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok((dir.join("recent.json"), guard))
}

fn read(path: &Path) -> Result<Option<Vec<PathBuf>>> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(m) => ensure!(m.is_file(), "expected a regular recent list"),
    }
    let file = storage::open_input(path)?;
    let m = file.metadata()?;
    ensure!(
        m.uid() == unsafe { libc::geteuid() } && m.nlink() == 1 && m.mode() & 0o7777 == 0o600,
        "expected a private recent list with mode 0600"
    );
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_BYTES, "recent list too large");
    // Serde accepts positional structs too. Never overwrite an unrelated array.
    ensure!(
        bytes.trim_ascii_start().starts_with(b"{"),
        "invalid recent list"
    );
    let index: Index = serde_json::from_slice(&bytes)?;
    ensure!(
        index.weave_recent_v1.len() <= LIMIT,
        "too many recent files"
    );
    let mut paths = Vec::new();
    for name in index.weave_recent_v1 {
        let path = match name {
            Name::Text(s) => PathBuf::from(s),
            Name::Bytes(b) => PathBuf::from(OsString::from_vec(b)),
        };
        ensure!(
            path.is_absolute()
                && !path.as_os_str().as_encoded_bytes().contains(&0)
                && !paths.contains(&path),
            "invalid recent path"
        );
        paths.push(path);
    }
    Ok(Some(paths))
}

fn update(new: Option<PathBuf>, old: Option<&Path>) -> Result<()> {
    let (path, _guard) = locked_index()?;
    let current = read(&path)?;
    let replace = current.is_some();
    let mut paths = current.unwrap_or_default();
    // A stale entry's parent may now be a symlink. Prefer the displayed
    // path, but also support removing an open document by its alias.
    let old = match old {
        Some(p) if paths.iter().any(|entry| entry == p) => Some(p.to_owned()),
        Some(p) => Some(storage::workflow_path(p)?),
        None => None,
    };
    if (old.is_none() && paths.first() == new.as_ref())
        || (new.is_none() && !paths.iter().any(|p| Some(p) == old.as_ref()))
    {
        return Ok(());
    }
    paths.retain(|p| Some(p) != old.as_ref() && Some(p) != new.as_ref());
    if let Some(new) = new {
        paths.insert(0, new);
    }
    let index = Index {
        weave_recent_v1: paths
            .into_iter()
            .take(LIMIT)
            .map(|p| match p.into_os_string().into_string() {
                Ok(s) => Name::Text(s),
                Err(raw) => Name::Bytes(raw.into_vec()),
            })
            .collect(),
    };
    let bytes = serde_json::to_vec(&index)?;
    ensure!(bytes.len() <= MAX_BYTES, "recent list too large");
    storage::publish(
        &path,
        replace,
        |file| Ok(file.write_all(&bytes)?),
        |_| Ok(()),
    )
}
