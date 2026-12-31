//! Bind terminal confirmation to the saved evidence the operator inspected.
//! The CLI can still target a revision directly. MCP callers additionally
//! require the workspace checks and local operator grants in scoped.rs.
use super::{
    Action, Journal, Preview, Resolution, Saved, Snapshot, StaleRevision, State, Summary, Update,
    Workflow, execute_claimed, journal, preview_snapshot, resolve_claimed,
};
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{self, Write},
    sync::atomic::AtomicBool,
};

// Hash the same projection for a completed job, an inspection, a preview
// and a claim. Never duplicate large outputs. Include the original working
// directory identity (omitted from public JSON) and both phases before any
// pending undo rows are synthesized for display.
pub(super) fn evidence(info: &Summary, data: &Snapshot) -> Result<[u8; 32]> {
    projection(info, &data.workflow, &data.records, &data.rollback)
}

fn projection(
    info: &Summary,
    workflow: &Workflow,
    records: impl serde::Serialize,
    rollback: impl serde::Serialize,
) -> Result<[u8; 32]> {
    struct Sink(Sha256);
    impl Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut hash = Sink(Sha256::new());
    serde_json::to_writer(
        &mut hash,
        &(
            info,
            &info.identity,
            &info.sample,
            workflow,
            records,
            rollback,
        ),
    )?;
    Ok(hash.0.finalize().into())
}

/// One immutable review basis. A later read must match the exact records,
/// even if a stopped journal was replaced with a copy at the same revision.
#[derive(Clone, Debug)]
pub struct Inspection {
    id: String,
    revision: u64,
    digest: [u8; 32],
}

impl Saved {
    /// Only an interactive client holding a review open needs a fingerprint.
    /// Reconstruct the original plan order by reference. Pending rollback rows
    /// are display placeholders added by Snapshot::saved, never undo attempts.
    pub fn inspection(&self) -> Result<Inspection> {
        let records: Vec<_> = self
            .plan
            .steps
            .iter()
            .map(|step| &self.report.nodes[&step.id])
            .collect();
        let rollback: BTreeMap<_, _> = self
            .report
            .rollback
            .iter()
            .filter(|(_, record)| !matches!(record.state, State::Pending))
            .collect();
        Ok(Inspection {
            id: self.info.run_id.clone(),
            revision: self.info.revision,
            digest: projection(&self.info, &self.workflow, records, rollback)?,
        })
    }
}

impl Inspection {
    fn verify(&self, info: &Summary, data: &Snapshot) -> Result<()> {
        info.expect(Some(self.revision))?;
        ensure!(
            evidence(info, data)? == self.digest,
            StaleRevision(
                "Saved run changed. Inspect the current results before continuing".into()
            )
        );
        Ok(())
    }

    fn read(&self) -> Result<(Summary, Snapshot)> {
        let (info, data) = journal::read(&self.id)?;
        self.verify(&info, &data)?;
        Ok((info, data))
    }

    fn claim(&self) -> Result<(Journal<'static>, Snapshot)> {
        let journal = Journal::claim(&self.id, Some(self.revision))?;
        let data = journal.load()?;
        self.verify(&journal.info, &data)?;
        Ok((journal, data))
    }

    /// Check again before showing a reconciliation choice.
    pub fn check(&self) -> Result<()> {
        self.read().map(|_| ())
    }

    pub fn preview(&self, action: Action) -> Result<ReviewedAction> {
        let (info, data) = self.read()?;
        let plan = preview_snapshot(info, data, Some(self.revision), &action)?;
        Ok(ReviewedAction {
            basis: self.clone(),
            action,
            plan,
        })
    }

    pub fn resolve(&self, step: &str, decision: Resolution) -> Result<Saved> {
        let (journal, data) = self.claim()?;
        resolve_claimed(journal, data, step, decision)
    }
}

/// The action and its plan travel together. The editor consumes this value
/// when dispatching, including for a fresh run that leaves its source intact.
pub struct ReviewedAction {
    basis: Inspection,
    action: Action,
    plan: Preview,
}

impl ReviewedAction {
    pub fn plan(&self) -> &Preview {
        &self.plan
    }

    pub fn action(&self) -> &Action {
        &self.action
    }

    pub fn execute(
        self,
        jobs: usize,
        cancel: &AtomicBool,
        observe: impl Fn(Update<'_>) + Sync,
    ) -> Result<Saved> {
        let (journal, data) = self.basis.claim()?;
        execute_claimed(journal, data, self.action, jobs, cancel, observe)
    }
}
