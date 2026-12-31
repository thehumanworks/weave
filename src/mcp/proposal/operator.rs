//! Local terminal access to the same private tickets as `weave approve`.
//! The server never receives the list or the operator's review text.
use super::{Action, Proposal, Ticket, Workspace, local, safe_json, selected};
use anyhow::{Context, Result, ensure};
use std::io;
use weave::{
    approval::{self, Resolution, Selection},
    document::Document,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Create,
    Edit,
    Run,
    Retry,
    Resume,
    Rollback,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Row {
    selection: Selection,
    pub kind: Kind,
    pub summary: String,
}

impl Row {
    pub fn id(&self) -> &str {
        self.selection.id()
    }

    pub fn approved(&self) -> bool {
        self.selection.approved()
    }
}

fn workspace(doc: &Document) -> Result<Workspace> {
    // The editor may have opened /var/... while getcwd returns /private/var/....
    // Check the directory again at confirmation in case the alias moved.
    let name = doc.name_in_working_directory()?;
    Workspace::current(name.to_str().context("expected a UTF-8 file name")?)
}

pub(crate) fn list(doc: &Document) -> Result<Vec<Row>> {
    let here = workspace(doc)?;
    Ok(approval::entries()?
        .into_iter()
        .filter_map(|(selection, bytes)| {
            let proposal: Proposal = serde_json::from_slice(&bytes).ok()?;
            if proposal.version != 1 || proposal.workspace != here {
                return None;
            }
            let (kind, summary) = match proposal.action {
                Action::Create { .. } => (Kind::Create, "New file".into()),
                Action::Edit { request, .. } => (Kind::Edit, request.summary()?),
                Action::Execute(intent) => intent.summary(),
            };
            Some(Row {
                selection,
                kind,
                summary,
            })
        })
        .collect())
}

// A panel must contain the complete change. The separate streaming CLI
// review remains available for an unusually large expanded recovery plan.
#[derive(Default)]
struct Text(Vec<u8>);

impl io::Write for Text {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.len().saturating_add(bytes.len()) > 2 * 1024 * 1024 {
            return Err(io::Error::other("review too large for editor"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) struct Review {
    pub row: Row,
    ticket: Ticket,
    pub body: String,
    pub can_allow: bool,
}

impl Review {
    pub fn open(row: Row, doc: &Document, dirty: bool) -> Result<Self> {
        let here = workspace(doc)?;
        let bytes = row.selection.load()?;
        let ticket = Ticket::decode(row.id(), bytes, Some(&here.file)).map_err(local)?;
        ensure!(ticket.proposal.workspace == here, "wrong workspace");
        let mut detail = Text::default();
        let checked = ticket.describe(&mut detail, true);
        let approved = row.approved();
        let current = Self::current(doc, &here, row.kind);
        let state = if approved { "Allowed" } else { "Pending" };
        let mut body = format!("{}\n{state} · {}\n", safe_json(&here.file)?, &row.id()[..8]);
        if dirty {
            body.push_str("Unsaved draft. Save or undo before allowing.\n");
        } else if !current {
            body.push_str("File changed. Reload before allowing.\n");
        }
        let can_allow = !approved && checked.is_ok() && !dirty && current;
        if checked.is_ok() {
            body.push_str(&String::from_utf8(detail.0)?);
        } else {
            body.push_str(
                "Cannot verify the full action. Check locally or request a new proposal.\n",
            );
            body.push_str(&format!("weave approve {}\n", row.id()));
        }
        body.push_str(&format!("ID {}\nIn {}", row.id(), safe_json(&here.path)?));
        Ok(Self {
            row,
            ticket,
            body,
            can_allow,
        })
    }

    fn current(doc: &Document, here: &Workspace, kind: Kind) -> bool {
        if kind == Kind::Create {
            // The ticket's describe() checks absence both here and again
            // under the approval lock. Never grant from an older saved file.
            !doc.is_published()
        } else {
            selected(&here.file).is_ok_and(|disk| disk.original_bytes() == doc.original_bytes())
        }
    }

    pub fn file(&self) -> Result<String> {
        safe_json(&self.ticket.proposal.workspace.file)
    }

    pub fn resolve(&self, doc: &Document, dirty: bool, operation: Resolution) -> Result<()> {
        // A later publication or run rechecks the source or retained revision
        // separately at admission. This transition only changes the ticket.
        self.row
            .selection
            .resolve(&self.ticket.bytes, operation, || {
                let here = workspace(doc)?;
                ensure!(self.ticket.proposal.workspace == here, "workspace changed");
                if operation == Resolution::Allow {
                    ensure!(self.can_allow && !dirty, "review the saved file first");
                    self.ticket.describe(&mut io::sink(), true)?;
                    ensure!(
                        Self::current(doc, &here, self.row.kind),
                        "file changed since review"
                    );
                }
                Ok(())
            })
    }
}
