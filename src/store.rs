//! Global names resolve to ordinary documents. Never change the working
//! directory or fall back between stores, even if a name is missing.
use std::{
    env, fs, io,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use weave::document::Document;

#[derive(clap::Args, Clone, Copy, Default)]
pub struct Store {
    /// Use the per-user workflow store. Supply a name instead of a path.
    #[arg(long)]
    pub global: bool,
}

pub const GLOBAL: Store = Store { global: true };

fn global_name(file: &Path) -> Result<&str> {
    let raw = file.to_str().context("Use a UTF-8 workflow name")?;
    let name = raw.strip_suffix(".json").unwrap_or(raw);
    ensure!(
        !name.is_empty()
            && name.trim() == name
            && !name.starts_with(['.', '-'])
            && !name.ends_with(".json")
            && !name.contains(['/', '\\'])
            && !name.contains(char::is_control),
        "Use a single global workflow name, for example review or review.json"
    );
    Ok(name)
}

fn global_dir() -> Result<PathBuf> {
    let absolute = |key| {
        env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let config = absolute("XDG_CONFIG_HOME")
        .or_else(|| absolute("HOME").map(|p| p.join(".config")))
        .context("Set HOME or XDG_CONFIG_HOME to an absolute path for global workflows")?;
    Ok(config.join("weave/workflows"))
}

pub fn is_global(path: &Path) -> bool {
    path.is_absolute() && global_dir().is_ok_and(|dir| path.parent() == Some(&dir))
}

impl Store {
    fn directory(self, create: bool) -> Result<PathBuf> {
        if !self.global {
            return Ok(".".into());
        }
        let dir = global_dir()?;
        if create {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
                .with_context(|| format!("cannot create {}", dir.display()))?;
        }
        match dir.symlink_metadata() {
            Err(e) if !create && e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
            Ok(meta) => ensure!(
                meta.is_dir()
                    && meta.uid() == unsafe { libc::geteuid() }
                    && meta.mode() & 0o022 == 0,
                "Expected a directory owned by you without group or public write access at {}",
                dir.display()
            ),
        }
        Ok(dir)
    }

    pub fn path(self, file: &Path) -> Result<PathBuf> {
        self.resolve(file, false)
    }

    pub fn destination(self, file: &Path) -> Result<PathBuf> {
        self.resolve(file, true)
    }

    fn resolve(self, file: &Path, create: bool) -> Result<PathBuf> {
        if !self.global {
            return Ok(file.into());
        }
        let name = global_name(file)?;
        Ok(self.directory(create)?.join(format!("{name}.json")))
    }

    /// Return the exact argument to pass back to this store. Include empty
    /// drafts, skip unrelated files, and never follow a directory entry link.
    pub fn list(self) -> Result<Vec<PathBuf>> {
        let dir = self.directory(false)?;
        let entries = match fs::read_dir(&dir) {
            Err(e) if self.global && e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
            result => result?,
        };
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let mut name = PathBuf::from(entry.file_name());
            if self.global {
                if name.extension().is_none_or(|ext| ext != "json") || global_name(&name).is_err() {
                    continue;
                }
                name.set_extension("");
            }
            if Document::open(&entry.path()).is_ok() {
                names.push(name);
            }
        }
        names.sort_unstable();
        Ok(names)
    }
}
