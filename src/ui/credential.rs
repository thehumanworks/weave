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
    // Native-store failures and recovery guidance need a scrollable page on a phone.
    fn key_feedback(&mut self, outcome: Result<impl Into<String>>) {
        match outcome {
            Ok(message) => self.notice(message),
            Err(err) => self.review(
                "OpenAI key error",
                format!(
                    "{err}\n\nSet OPENAI_API_KEY before launching Weave to use an environment key."
                ),
                None,
            ),
        }
    }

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
                self.notice("Env before OS store");
            }
            Credential::Status => {
                self.key_feedback(
                    weave::credentials::status().map(|source| format!("Key · {source}")),
                );
            }
            Credential::Set => {
                self.mode = Mode::Secret(key::Entry::default());
                self.notice("Paste a key · hidden");
            }
            Credential::Save => {
                if let Mode::Secret(entry) = &mut self.mode {
                    let api_key = entry.take()?;
                    self.escape();
                    self.key_feedback(key::save(api_key));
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
                self.key_feedback(key::remove());
            }
        }
        Ok(())
    }
}
