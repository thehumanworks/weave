//! Pin a saved, local selection. Walk each parent through the workspace
//! descriptor so links cannot redirect a later check outside that selection.
use crate::{document, model::Workflow, recovery::RunScope};
use anyhow::{Context, Result};
use rustix::fs::{self, Mode, OFlags};
use std::{
    fs::File,
    path::{Component, Path, PathBuf},
};

pub struct Source {
    pub scope: RunScope,
    pub workflow: Workflow,
    path: PathBuf,
    original: Vec<u8>,
}

impl Source {
    pub fn open(path: &Path) -> Result<Self> {
        document::filename(path)?;
        let cwd = std::env::current_dir()?;
        let path = path.strip_prefix(&cwd).unwrap_or(path).to_owned();
        let original = read(&path)?;
        let workflow = document::parse(&original)
            .map_err(|_| anyhow::anyhow!("invalid workflow · check with weave validate"))?;
        let scope = RunScope::new(&path)?;
        Ok(Self {
            scope,
            workflow,
            path,
            original,
        })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.original
    }

    /// Check exact saved bytes, including formatting, after any wait for
    /// the journal writer. Effects always use the immutable reviewed copy.
    pub fn current(&self) -> bool {
        self.verify().unwrap_or(false)
    }

    fn verify(&self) -> Result<bool> {
        if self.scope.context() != RunScope::new(&self.path)?.context() {
            return Ok(false);
        }
        Ok(read(&self.path)? == self.original)
    }
}

fn read(path: &Path) -> Result<Vec<u8>> {
    let name = document::filename(path)?;
    let parent = path.parent().context("choose a saved workflow")?;
    let mut dir = File::open(".")?;
    for c in parent.components() {
        if c == Component::CurDir {
            continue;
        }
        let Component::Normal(part) = c else {
            anyhow::bail!("choose a file under the working directory")
        };
        document::exact_name(&dir, part)?;
        dir = File::from(fs::openat(
            &dir,
            part,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW,
            Mode::empty(),
        )?);
    }
    if let Some(state) = crate::storage::state_dir().filter(|p| p.is_dir()) {
        crate::plan::check_outside_state(path, &state)?;
    }
    document::read_selected(&dir, name)
}
