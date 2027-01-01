//! Browser actions carry exact paths. Labels are only for display. A switch
//! never replaces the editor until a complete, checked destination is ready.
use super::*;
use crate::store::GLOBAL;
use std::{fs, path::PathBuf};
use weave::recent;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PathField {
    Open,
    New,
    NewGlobal,
    CopyGlobal,
    Duplicate,
    Rename,
    SaveAs,
}

impl PathField {
    pub fn title(self) -> &'static str {
        match self {
            Self::Open => "Open file or folder",
            Self::New => "New workflow",
            Self::NewGlobal => "New global workflow",
            Self::CopyGlobal => "Copy to global store",
            Self::Duplicate => "Duplicate draft",
            Self::Rename => "Rename file",
            Self::SaveAs => "Save a copy · new path",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Destination {
    Open(PathBuf),
    Recent(PathBuf),
    New(PathBuf),
    Reload,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum File {
    Home,
    Compare,
    Combine,
    Browse(PathBuf),
    Global,
    Recent,
    Forget(PathBuf),
    Switch(Destination),
    SaveThen(Destination),
    DiscardThen(Destination),
    Delete,
    Scroll(Key),
}

fn field(kind: PathField) -> Action {
    Action::Field(Field::Workflow(kind))
}

pub(super) fn label(path: &Path) -> String {
    crate::output::label(path.as_os_str())
}

impl Editor {
    fn files(&mut self) {
        let mut menu = Menu::new(format!("Files · {}", label(self.doc.path())));
        menu.add('n', "New", field(PathField::New));
        menu.add(
            'o',
            "Open",
            Action::File(File::Browse(
                self.doc.path().parent().unwrap_or(Path::new("")).into(),
            )),
        );
        menu.add('r', "Recent", Action::File(File::Recent));
        menu.add('c', "Duplicate", field(PathField::Duplicate));
        if self.doc.is_published() {
            menu.add('m', "Rename", field(PathField::Rename));
            menu.add('d', "Delete", Action::File(File::Delete));
            menu.add('O', "Compare", Action::File(File::Compare));
        }
        menu.add('g', "Global workflows", Action::File(File::Global));
        self.menu(menu);
    }

    fn global_workflows(&mut self) -> Result<()> {
        let mut menu = Menu::new("Global workflows");
        menu.add('n', "New workflow", field(PathField::NewGlobal));
        menu.add('c', "Copy draft here", field(PathField::CopyGlobal));
        for name in GLOBAL.list()? {
            let path = GLOBAL.path(&name)?;
            menu.add(
                ' ',
                label(&name),
                Action::File(File::Switch(Destination::Open(path))),
            );
        }
        self.menu(menu);
        Ok(())
    }

    fn browse(&mut self, dir: &Path) -> Result<()> {
        let dir = std::path::absolute(if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        })?;
        // Follow a typed directory before computing its parent, including
        // "link/.." paths where popping a lexical component would go astray.
        let dir = dir.canonicalize().unwrap_or(dir);
        let mut menu = Menu::new(format!("Open · {}", label(&dir)));
        menu.add('p', "Enter path", field(PathField::Open));
        menu.add('r', "Recent", Action::File(File::Recent));
        if let Some(parent) = dir.parent() {
            menu.add('u', ".. Parent", Action::File(File::Browse(parent.into())));
        }
        // Keep path entry available even if the current folder disappeared.
        self.menu(menu);
        let mut entries = Vec::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() || kind.is_file() {
                entries.push((kind.is_file(), entry.path()));
            }
        }
        entries.sort_unstable();
        let Mode::Menu(menu) = &mut self.mode else {
            unreachable!()
        };
        for (regular, path) in entries {
            let name = label(Path::new(path.file_name().unwrap()));
            if regular {
                menu.add(
                    ' ',
                    name,
                    Action::File(File::Switch(Destination::Open(path))),
                );
            } else {
                menu.add(' ', format!("{name}/"), Action::File(File::Browse(path)));
            }
        }
        Ok(())
    }

    fn recents(&mut self) -> Result<()> {
        let mut menu = Menu::new("Recent");
        for path in recent::list()? {
            // Keep short names together, even beneath a long common prefix.
            let title = match (path.file_name(), path.parent()) {
                (Some(name), Some(folder)) => {
                    format!("{} · {}", label(Path::new(name)), label(folder))
                }
                _ => label(&path),
            };
            menu.add(
                ' ',
                title,
                Action::File(File::Switch(Destination::Recent(path))),
            );
        }
        if menu.items.is_empty() {
            menu.add('b', "No recent files", Action::File(File::Home));
        }
        self.menu(menu);
        Ok(())
    }

    pub(super) fn file_action(&mut self, file: File, view: View) -> Result<()> {
        ensure!(!self.live.running(), "Stop the run first");
        match file {
            File::Home => self.files(),
            File::Compare => {
                self.notice("");
                self.compare()?;
            }
            File::Combine => self.ask_combine()?,
            File::Browse(dir) => self.browse(&dir)?,
            File::Global => self.global_workflows()?,
            File::Recent => self.recents()?,
            File::Forget(path) => {
                recent::remove(&path)?;
                self.recents()?;
            }
            File::Scroll(key) => {
                if let Mode::Edit(Field::Workflow(_), input) = &mut self.mode {
                    input.key(key, view.field_width());
                }
            }
            File::Switch(to) if self.dirty() => {
                let mut menu = Menu::confirm("Unsaved edits");
                menu.add('b', "Back", Action::Back);
                menu.add(
                    's',
                    "Save & continue",
                    Action::File(File::SaveThen(to.clone())),
                );
                menu.add(
                    'd',
                    "Discard & continue",
                    Action::File(File::DiscardThen(to)),
                );
                self.menu(menu);
            }
            File::SaveThen(to) => {
                self.save_workflow()?;
                self.switch(to, view)?;
            }
            File::Switch(to) | File::DiscardThen(to) => self.switch(to, view)?,
            File::Delete => {
                self.require_active_base()?;
                ensure!(self.doc.is_published(), "Save the file first");
                let title = if self.dirty() {
                    "Delete + lose edits?"
                } else {
                    "Delete workflow?"
                };
                let path = std::path::absolute(self.doc.path())?;
                self.review(
                    title,
                    format!("{}\n\nCannot undo.", label(&path)),
                    Some(runs::Decision::Delete),
                );
            }
        }
        Ok(())
    }

    pub(super) fn path_input(&self, kind: PathField) -> Result<String> {
        ensure!(!self.live.running(), "Stop the run first");
        let base = match kind {
            PathField::Open | PathField::SaveAs => return Ok(String::new()),
            PathField::Duplicate | PathField::CopyGlobal => "copy",
            PathField::Rename => "renamed",
            PathField::New | PathField::NewGlobal => "workflow",
        };
        let global = matches!(kind, PathField::NewGlobal | PathField::CopyGlobal);
        // A global document should not turn ordinary New and Duplicate
        // actions into global writes. Rename still stays beside its source.
        let local = matches!(kind, PathField::New | PathField::Duplicate)
            && crate::store::is_global(self.doc.path());
        for i in 1..=10000 {
            let name = if i == 1 {
                format!("{base}.json")
            } else {
                format!("{base}-{i}.json")
            };
            let path = if global {
                GLOBAL.path(Path::new(&name))?
            } else if local {
                PathBuf::from(&name)
            } else {
                self.doc.path().with_file_name(&name)
            };
            // Save & continue might publish the source before creating New.
            if path == self.doc.path() {
                continue;
            }
            match path.symlink_metadata() {
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    return Ok(if global {
                        name
                    } else {
                        path.to_str().unwrap_or_default().to_owned()
                    });
                }
                Ok(_) => (),
                Err(_) => break,
            }
        }
        Ok(String::new())
    }

    pub(super) fn apply_path(&mut self, kind: PathField, path: PathBuf, view: View) -> Result<()> {
        ensure!(!self.live.running(), "Stop the run first");
        ensure!(!path.as_os_str().is_empty(), "Enter a file name");
        let path = if matches!(kind, PathField::NewGlobal | PathField::CopyGlobal) {
            GLOBAL.destination(&path)?
        } else {
            path
        };
        match kind {
            PathField::Open if path.is_dir() => self.browse(&path),
            PathField::Open => self.file_action(File::Switch(Destination::Open(path)), view),
            PathField::New | PathField::NewGlobal => {
                self.file_action(File::Switch(Destination::New(path)), view)
            }
            PathField::Duplicate | PathField::SaveAs | PathField::CopyGlobal => {
                let mut copy = Document::create(&path, self.graph().clone());
                let result = copy.save();
                if !copy.is_published() {
                    return result;
                }
                self.doc = copy;
                self.saved = self.current.clone();
                self.prior = None;
                self.live = Live::default();
                self.escape();
                self.published("Saved", None, result);
                Ok(())
            }
            PathField::Rename => {
                self.require_active_base()?;
                let old = self.doc.path().to_owned();
                let result = self.doc.rename_to(&path);
                if self.doc.path() == old {
                    return result;
                }
                self.live = Live::default();
                self.escape();
                self.published("Renamed", Some(&old), result);
                Ok(())
            }
        }
    }

    fn switch(&mut self, to: Destination, view: View) -> Result<()> {
        let (mut next, verb, result) = match &to {
            Destination::New(path) => {
                let mut next = Self::load(Document::create(path, Workflow::default()), self.jobs)?;
                let result = next.doc.save();
                if !next.doc.is_published() {
                    return result;
                }
                (next, "Created", result)
            }
            Destination::Open(path) | Destination::Recent(path) => {
                let loaded = Document::open(path).and_then(|doc| Self::load(doc, self.jobs));
                if loaded.is_err() && matches!(to, Destination::Recent(_)) {
                    let mut menu = Menu::new("Could not open");
                    menu.add('b', "Back", Action::Back);
                    menu.add(
                        'x',
                        format!("Forget {}", label(path)),
                        Action::File(File::Forget(path.clone())),
                    );
                    self.menu(menu);
                }
                (loaded?, "Opened", Ok(()))
            }
            Destination::Reload => {
                let mut fresh = Self::load(Document::open(self.doc.path())?, self.jobs)?;
                fresh.selected = self
                    .selected()
                    .ok()
                    .and_then(|n| {
                        fresh
                            .graph()
                            .nodes
                            .iter()
                            .position(|other| n.id == other.id)
                    })
                    .unwrap_or(0);
                (fresh, "Reloaded", Ok(()))
            }
        };
        next.renderer = self.renderer;
        next.phone = self.phone;
        next.repeat = self.repeat;
        next.sidebar = self.sidebar;
        next.zoom = self.zoom;
        next.fit(view);
        *self = next;
        self.published(verb, None, result);
        Ok(())
    }

    pub(super) fn delete_workflow(&mut self) -> Result<()> {
        ensure!(!self.live.running(), "Stop the run first");
        self.require_active_base()?;
        let path = self.doc.path().to_owned();
        let mut fresh = Self::load(Document::create(&path, Workflow::default()), self.jobs)?;
        fresh.renderer = self.renderer;
        fresh.phone = self.phone;
        fresh.repeat = self.repeat;
        fresh.sidebar = self.sidebar;
        fresh.zoom = self.zoom;
        let result = self.doc.delete();
        if self.doc.is_published() {
            // Leave the confirmation even on failure. Retrying must require
            // reviewing the current revision and making a new decision.
            self.files();
            return result;
        }
        *self = fresh;
        self.files();
        self.notice("Deleted");
        self.after_commit(result, recent::remove(&path));
        Ok(())
    }

    fn require_active_base(&self) -> Result<()> {
        ensure!(self.prior.is_none(), weave::document::Conflict);
        Ok(())
    }

    pub(super) fn save_workflow(&mut self) -> Result<()> {
        self.require_active_base()?;
        let result = self.doc.save();
        self.finish_save(result)
    }

    fn finish_save(&mut self, result: Result<()>) -> Result<()> {
        // After publication a directory sync error still leaves the new
        // bytes visible. Advance the comparison base even as we report
        // the uncertain durability and stop a pending file switch.
        if result.is_err()
            && self.current != self.saved
            && self.doc.original_bytes() == Some(self.current.as_slice())
        {
            self.saved = self.current.clone();
            anyhow::bail!("Saved · sync failed. Save again to confirm durability");
        }
        // Preserve the publication/flush distinction for I/O errors. The
        // event loop normally shows just the innermost cause.
        result.map_err(|err| {
            if err.is::<io::Error>() {
                anyhow::anyhow!("{err:#}")
            } else {
                err
            }
        })?;
        self.saved = self.current.clone();
        self.escape();
        self.published("Saved", None, Ok(()));
        Ok(())
    }

    fn published(&mut self, verb: &str, previous: Option<&Path>, result: Result<()>) {
        self.notice(format!("{verb} {}", label(self.doc.path())));
        self.after_commit(result, recent::record(self.doc.path(), previous));
    }

    pub(super) fn after_commit(&mut self, result: Result<()>, cache: Result<()>) {
        if let Err(err) = result {
            self.notice(format!("Sync failed · {err:#}"));
            self.error = true;
        } else if let Err(err) = cache {
            self.notice(format!("Recent unavailable · {err:#}"));
            self.error = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phone() -> View {
        View::new(Size {
            cols: 22,
            rows: 9,
            pixel_width: 0,
            pixel_height: 0,
        })
    }

    #[test]
    fn a_published_save_with_uncertain_durability_advances_both_bases() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("draft.json");
        fs::write(
            &path,
            weave::document::encode(&Workflow::default()).unwrap(),
        )
        .unwrap();
        let mut editor = Editor::open(&path, 1).unwrap();
        editor.action(Action::FailurePolicy, phone()).unwrap();
        // Drive the two boundaries also exercised with injected EIO in
        // document::sync_errors_preserve_the_revision_visible_to_other_writers.
        let failure = || Err(io::Error::other("sync failed").into());
        assert!(editor.finish_save(failure()).is_err());
        assert!(editor.dirty());
        editor.doc.save().unwrap();
        let published = fs::read(&path).unwrap();
        assert!(editor.finish_save(failure()).is_err());
        assert_eq!(editor.doc.original_bytes(), Some(published.as_slice()));
        assert_eq!(editor.saved.as_slice(), published);
        editor.action(Action::Undo, phone()).unwrap();
        assert!(editor.dirty());
        assert_eq!(fs::read(&path).unwrap(), published);
    }

    #[test]
    fn undo_across_equal_changes_still_requires_a_review() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("draft.json");
        fs::write(
            &path,
            weave::document::encode(&Workflow::default()).unwrap(),
        )
        .unwrap();
        let mut editor = Editor::open(&path, 1).unwrap();
        editor.action(Action::FailurePolicy, phone()).unwrap();
        fs::write(&path, &*editor.current).unwrap();
        editor.compare().unwrap();
        editor.ask_combine().unwrap();
        editor.confirm(phone()).unwrap();
        assert!(!editor.dirty());
        editor.action(Action::Undo, phone()).unwrap();
        assert!(
            editor.dirty(),
            "archived draft must not authorize an MCP grant"
        );
        assert!(editor.save_workflow().is_err());
        editor.action(Action::Redo, phone()).unwrap();
        assert!(!editor.dirty());
    }

    #[test]
    fn delete_is_a_fresh_decision_after_a_peer_edit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("line\n\x1b.json");
        fs::write(
            &path,
            weave::document::encode(&Workflow::default()).unwrap(),
        )
        .unwrap();
        let mut editor = Editor::open(&path, 1).unwrap();
        editor.action(Action::FailurePolicy, phone()).unwrap();
        editor.file_action(File::Delete, phone()).unwrap();
        let Mode::Review(review) = &editor.mode else {
            panic!()
        };
        assert!(review.title.contains("lose edits"));
        assert!(review.body.contains(&label(&path)));
        assert!(!review.body.contains('\x1b'));
        fs::write(&path, "changed").unwrap();
        assert!(editor.confirm(phone()).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "changed");
        assert!(editor.dirty());
        assert!(!matches!(editor.mode, Mode::Review(_)));
        editor.action(Action::Undo, phone()).unwrap();
        assert!(!editor.dirty());
    }

    #[test]
    fn suggestions_skip_links_and_a_racing_creator_cannot_replace_the_draft() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("missing", dir.path().join("copy.json")).unwrap();
        let path = dir.path().join("draft");
        let mut editor = Editor::open(&path, 1).unwrap();
        editor.action(Action::FailurePolicy, phone()).unwrap();
        editor.action(field(PathField::Duplicate), phone()).unwrap();
        let target = dir.path().join("copy-2.json");
        let Mode::Edit(_, input) = &editor.mode else {
            panic!()
        };
        assert_eq!(Path::new(input.value()), target);
        fs::write(&target, "peer").unwrap();
        assert!(editor.action(Action::Apply, phone()).is_err());
        assert!(matches!(editor.mode, Mode::Edit(_, _)));
        assert!(editor.dirty());
        assert_eq!(editor.doc.path(), path);
        assert_eq!(fs::read_to_string(target).unwrap(), "peer");
    }

    #[test]
    fn failed_dirty_reload_preserves_undo_and_the_previous_draft() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workflow");
        fs::write(
            &path,
            weave::document::encode(&Workflow::default()).unwrap(),
        )
        .unwrap();
        let mut editor = Editor::open(&path, 1).unwrap();
        editor.action(Action::FailurePolicy, phone()).unwrap();
        let draft = editor.current.clone();
        fs::write(path, "{}").unwrap();
        editor.action(Action::Reload, phone()).unwrap();
        assert!(editor.event(Event::Key(Key::Char('d')), phone()).is_err());
        assert_eq!(editor.current, draft);
        assert!(editor.dirty());
        editor.action(Action::Undo, phone()).unwrap();
        assert!(!editor.dirty());
    }
}
