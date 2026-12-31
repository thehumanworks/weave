//! Local consent only. Opening, browsing, granting and revoking never apply
//! an edit, dispatch a task, or start a listener.
use super::*;
use crate::mcp::operator::{self, Kind, Row};
use weave::approval::Resolution;

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Command {
    List,
    Open(Box<Row>),
    Ask(Resolution),
    Confirm,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Create => "Create",
            Self::Edit => "Edit",
            Self::Run => "Run",
            Self::Retry => "Retry",
            Self::Resume => "Resume",
            Self::Rollback => "Rollback",
        }
    }

    fn question(self) -> &'static str {
        match self {
            Self::Create => "Allow new file?",
            Self::Edit => "Allow one edit?",
            Self::Run => "Allow one run?",
            Self::Retry => "Allow one retry?",
            Self::Resume => "Allow one resume?",
            Self::Rollback => "Allow rollback?",
        }
    }
}

struct Question {
    operation: Resolution,
    body: String,
    scroll: usize,
}

pub(super) struct Panel {
    review: operator::Review,
    menu: Menu,
    question: Option<Question>,
}

impl Panel {
    pub fn title(&self) -> &'static str {
        match self.operation() {
            Some(Resolution::Revoke) => "Revoke proposal?",
            Some(Resolution::Allow) => self.review.row.kind.question(),
            None => match self.review.row.kind {
                Kind::Create => "Create proposal",
                Kind::Edit => "Edit proposal",
                Kind::Run => "Run proposal",
                Kind::Retry => "Retry proposal",
                Kind::Resume => "Resume proposal",
                Kind::Rollback => "Rollback proposal",
            },
        }
    }

    pub fn operation(&self) -> Option<Resolution> {
        self.question.as_ref().map(|q| q.operation)
    }

    pub fn body(&self) -> &str {
        self.question
            .as_ref()
            .map_or(&self.review.body, |q| &q.body)
    }

    pub fn can_allow(&self) -> bool {
        self.review.can_allow && self.question.is_none()
    }

    fn ask(&mut self, operation: Resolution, scroll: usize) -> Result<()> {
        ensure!(self.question.is_none(), "y confirm · Esc back");
        ensure!(
            operation == Resolution::Revoke || self.can_allow(),
            "cannot grant this"
        );
        let row = &self.review.row;
        let warning = match operation {
            Resolution::Revoke => "Withdraw ticket. Active work can still continue.",
            Resolution::Allow if row.kind == Kind::Create => {
                "One new file only.\nNo tasks run.\nNo listener starts."
            }
            Resolution::Allow if row.kind == Kind::Edit => {
                "One save only.\nNo tasks run.\nNo listener starts."
            }
            Resolution::Allow => "Can run once. May change files or incur charges.",
        };
        let body = format!(
            "{} · {}\n{}\n{warning}\nID {}",
            row.kind.label(),
            &row.id()[..8],
            self.review.file()?,
            row.id()
        );
        self.question = Some(Question {
            operation,
            body,
            scroll,
        });
        Ok(())
    }

    pub fn back(mut self, editor: &mut Editor) {
        editor.pages = view::Pages::default();
        if let Some(q) = self.question.take() {
            editor.scroll = q.scroll;
            editor.mode = Mode::Proposal(Box::new(self));
        } else {
            editor.menu(self.menu);
        }
    }
}

impl Editor {
    fn proposal_list(&mut self) -> Result<()> {
        // Refresh abandons the previous selection even if opening the store
        // fails. A later y, Enter or tap must never answer an old question
        // or fall through to the canvas.
        let mut unavailable = Menu::new("Proposals · retry");
        unavailable.kind = MenuKind::Proposals;
        self.menu(unavailable);
        let rows = operator::list(&self.doc)?;
        let mut menu = Menu::new("Proposals");
        menu.kind = MenuKind::Proposals;
        for row in rows {
            let name = format!("{} {}", row.kind.label(), &row.id()[..8]);
            menu.add(' ', name, Action::Proposals(Command::Open(Box::new(row))));
        }
        if menu.items.is_empty() {
            menu.title = "Proposals · none".into();
        }
        self.menu(menu);
        Ok(())
    }

    pub(super) fn proposals(&mut self, command: Command) -> Result<()> {
        self.grab = None;
        self.pages = view::Pages::default();
        match command {
            Command::List => self.proposal_list()?,
            Command::Open(row) => {
                let review = operator::Review::open(*row, &self.doc, self.dirty())
                    .map_err(|_| anyhow::anyhow!("Changed · P refresh"))?;
                let Mode::Menu(menu) = std::mem::take(&mut self.mode) else {
                    return Ok(());
                };
                self.mode = Mode::Proposal(Box::new(Panel {
                    review,
                    menu,
                    question: None,
                }));
                self.scroll = 0;
            }
            Command::Ask(operation) => {
                if let Mode::Proposal(panel) = &mut self.mode {
                    panel.ask(operation, self.scroll)?;
                    self.scroll = 0;
                }
            }
            Command::Confirm => {
                let Mode::Proposal(panel) = &self.mode else {
                    return Ok(());
                };
                let Some(operation) = panel.operation() else {
                    return Ok(());
                };
                let result = panel.review.resolve(&self.doc, self.dirty(), operation);
                // Disarm before any fallible refresh. A late error can leave
                // publication uncertain; never repeat on another key press.
                let refreshed = self.proposal_list();
                result.map_err(|_| anyhow::anyhow!("Check ticket · P"))?;
                // A different record may be unreadable. Preserve the actual
                // decision even when rebuilding the rest of the list fails.
                self.notice(match (operation, refreshed.is_ok()) {
                    (Resolution::Allow, true) => "Allowed once",
                    (Resolution::Allow, false) => "Allowed once · P",
                    (Resolution::Revoke, true) => "Revoked",
                    (Resolution::Revoke, false) => "Revoked · P",
                });
            }
        }
        Ok(())
    }
}
