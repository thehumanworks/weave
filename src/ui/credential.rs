use super::*;
use crate::key;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Credential {
    Menu,
    Status,
    Set,
    Save,
    Clear,
    Delete,
    ConfirmDelete,
}

impl Editor {
    pub(super) fn credential(&mut self, op: Credential) -> Result<()> {
        use Action::Credential as Do;
        ensure!(
            !self.live.running(),
            "Stop the run before changing credentials"
        );
        match op {
            Credential::Menu => {
                let mut menu = Menu::new("OpenAI API key");
                menu.add('s', "Check source", Do(Credential::Status));
                menu.add('a', "Add or replace", Do(Credential::Set));
                menu.add('d', "Remove stored key", Do(Credential::Delete));
                self.menu(menu);
                self.notice("Environment first, then OS store");
            }
            Credential::Status => {
                let source = weave::credentials::status()?;
                self.notice(format!("Key source · {source}"));
            }
            Credential::Set => {
                self.mode = Mode::Secret(key::Entry::default());
                self.notice("Paste a key · hidden");
            }
            Credential::Save => {
                if let Mode::Secret(entry) = &mut self.mode {
                    let api_key = entry.take()?;
                    self.escape();
                    self.notice(key::save(api_key)?);
                }
            }
            Credential::Clear => {
                if let Mode::Secret(entry) = &mut self.mode {
                    entry.edit(Key::Ctrl('u'))?;
                }
            }
            Credential::Delete => {
                let mut menu = Menu::new("Remove stored key?");
                menu.add('n', "Keep key", Action::Back);
                menu.add('y', "Remove from OS store", Do(Credential::ConfirmDelete));
                self.menu(menu);
            }
            Credential::ConfirmDelete => {
                self.escape();
                self.notice(key::remove()?);
            }
        }
        Ok(())
    }
}
