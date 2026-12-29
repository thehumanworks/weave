//! Filesystem checks belong to a particular execution, never a graph or saved snapshot.
use std::{
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, ensure};

use super::{Plan, file_path};

type Identity = (u64, u64);

struct Location {
    // Compare existing files by inode, and names yet to be created relative to
    // their nearest existing directory. Keep its path for subtree checks.
    file: Option<Identity>,
    directory: Identity,
    suffix: PathBuf,
    absolute: PathBuf,
}

impl Location {
    fn new(path: &Path) -> Result<Self> {
        Self::resolve(path).with_context(|| format!("cannot check file path {path:?}"))
    }

    fn resolve(path: &Path) -> Result<Self> {
        let path = std::path::absolute(path)?;
        let file = match path.metadata() {
            Ok(m) => Some((m.dev(), m.ino())),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };

        // Resolve symlinks *before* interpreting '..'. A missing directory
        // may appear before a retry, so compare its suffix without creating it.
        let mut dir = PathBuf::from("/");
        let mut suffix = PathBuf::new();
        for component in path.components() {
            if component == Component::ParentDir {
                if !suffix.pop() {
                    dir.pop();
                }
            } else if suffix.as_os_str().is_empty() {
                let next = dir.join(component);
                match next.metadata() {
                    Ok(m) if m.is_dir() => dir = next.canonicalize()?,
                    Ok(_) => suffix.push(component),
                    Err(e) if e.kind() == ErrorKind::NotFound => suffix.push(component),
                    Err(e) => return Err(e.into()),
                }
            } else {
                suffix.push(component);
            }
        }
        let meta = dir.metadata()?;
        // APFS and HFS+ can treat different Unicode spellings as the
        // same missing name. Existing files also have an inode identity.
        #[cfg(target_os = "macos")]
        if let Some(name) = suffix.to_str().filter(|s| !s.is_empty()) {
            use unicode_normalization::UnicodeNormalization;
            let dir_name = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes())?;
            // SAFETY: dir_name is a live, NUL-terminated string.
            let insensitive =
                unsafe { libc::pathconf(dir_name.as_ptr(), libc::_PC_CASE_SENSITIVE) } == 0;
            let mut normalized = name.nfd().collect::<String>();
            if insensitive {
                normalized = normalized.to_lowercase();
            }
            suffix = normalized.into();
        }
        Ok(Self {
            file,
            directory: (meta.dev(), meta.ino()),
            absolute: dir.join(&suffix),
            suffix,
        })
    }

    fn aliases(&self, other: &Self) -> bool {
        (self.file.is_some() && self.file == other.file)
            || (self.directory == other.directory && self.suffix == other.suffix)
    }

    fn check_outside(&self, state: &Self) -> Result<()> {
        ensure!(
            !self.absolute.starts_with(&state.absolute)
                && !(self.directory == state.directory && self.suffix.starts_with(&state.suffix)),
            "file path {:?} is inside Weave's private state directory",
            self.absolute
        );
        Ok(())
    }
}

pub(crate) fn check_outside_state(path: &Path, state_dir: &Path) -> Result<()> {
    Location::new(path)?.check_outside(&Location::new(state_dir)?)
}

impl Plan {
    /// Bind the file checks to the same state location used by the journal.
    pub fn check_at(&self, workflow: Option<&Path>) -> Result<()> {
        self.check_inputs()?;
        self.check_files(workflow, crate::storage::state_dir().as_deref())
    }

    /// Recheck native paths in the execution working directory before each run.
    /// Only replacement targets small enough to be workflows need a content check.
    pub fn check_files(&self, workflow: Option<&Path>, state_dir: Option<&Path>) -> Result<()> {
        let files = self
            .steps
            .iter()
            .enumerate()
            .filter_map(|(i, step)| file_path(&step.task).map(|path| (i, step, path)));
        if !files.clone().any(|(_, step, _)| step.task.is_writer()) {
            // Readers can share files freely outside the private run store.
            if let Some(state) = state_dir {
                for (_, _, path) in files {
                    super::check_outside_state(path, state)?;
                }
            }
            return Ok(());
        }
        let workflow = workflow.map(Location::new).transpose()?;
        let state = state_dir.map(Location::new).transpose()?;
        let mut seen = Vec::<(usize, Location)>::new();
        for (i, step, path) in files {
            let writer = step.task.is_writer();
            let here = Location::new(path)?;
            if let Some(state) = &state {
                here.check_outside(state)?;
            }
            ensure!(
                !writer || !workflow.as_ref().is_some_and(|p| here.aliases(p)),
                "node {} would overwrite the workflow at {path:?}",
                step.id
            );
            if step.task.overwrite() {
                crate::document::guard_output(path).with_context(|| format!("node {}", step.id))?;
            }
            for (j, there) in &seen {
                if !here.aliases(there) {
                    continue;
                }
                let previous = &self.steps[*j];
                let wrote = previous.task.is_writer();
                ensure!(
                    !(writer && wrote),
                    "multiple writers {} and {} target {path:?}",
                    previous.id,
                    step.id
                );
                ensure!(
                    !(writer || wrote) || self.depends_on(i, *j),
                    "nodes {} and {} read and write {path:?} without a dependency",
                    previous.id,
                    step.id
                );
            }
            seen.push((i, here));
        }
        Ok(())
    }

    // Steps are topologically ordered. Include package gates, even when no
    // input port on the nested step refers to the earlier node.
    fn depends_on(&self, later: usize, earlier: usize) -> bool {
        let mut reachable = vec![false; later + 1];
        reachable[later] = true;
        for i in (earlier + 1..=later).rev() {
            if reachable[i] {
                for &parent in &self.steps[i].dependencies {
                    reachable[parent] = true;
                }
            }
        }
        reachable[earlier]
    }
}
