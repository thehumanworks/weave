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
            // The key form's Save target sits over Run on a narrow phone.
            // Replace the form with a passive receipt even on success.
            Ok(message) if matches!(self.mode, Mode::Secret(_)) => {
                self.review("OpenAI key", message.into(), None)
            }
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
                    self.key_feedback(key::save(api_key));
                }
            }
            Credential::Clear => {
                if let Mode::Secret(entry) = &mut self.mode {
                    entry.edit(Key::Ctrl('u'))?;
                }
            }
            Credential::Delete => {
                let mut menu = Menu::confirm("Remove stored key?");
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

#[cfg(test)]
#[test]
fn saving_a_key_returns_a_receipt_without_exposing_run_or_save() {
    // Exercise both native outcomes without calling a provider or key store.
    let mut e = Editor::load(
        Document::create(Path::new("draft.json"), Workflow::default()),
        1,
    )
    .unwrap();
    for outcome in [
        Ok("Saved in OS store"),
        Err(anyhow::anyhow!("store unavailable")),
    ] {
        e.credential(Credential::Set).unwrap();
        e.key_feedback(outcome);
        assert!(matches!(e.mode, Mode::Review(_)));
        for cols in 22..=180 {
            let v = View::new(Size {
                cols,
                rows: 9,
                pixel_width: 0,
                pixel_height: 0,
            });
            for x in i32::from(cols) * 2 / 3..i32::from(cols) {
                assert!(matches!(
                    v.button_at(&e, (x, v.bar())),
                    Some(Action::Scroll(_))
                ));
            }
        }
    }
}
