//! Reuse the ordinary preview, claim and drive paths for a caller authorized
//! for one file and one original workspace. Review and approved recovery
//! must agree on what to keep, even across a stopped journal restore.
use std::sync::atomic::{AtomicBool, Ordering};

use super::review::evidence;
use anyhow::{Result, ensure};

use super::{
    Action, Journal, Preview, RunScope, Saved, Snapshot, State, Update, Workflow, drive,
    execute_claimed, preview_snapshot,
};

/// Reasons an operator-scoped recovery cannot be previewed. Underlying
/// journal errors and private file names stay local to the CLI.
#[derive(Debug)]
pub enum Refusal {
    Unavailable,
    Stale,
    NativeFiles,
    UnknownEffects,
    CannotRecover,
}

/// A recovery review represents one immutable read of the saved evidence.
pub struct Review {
    workflow: Workflow,
    preview: Preview,
    action: Action,
    evidence: [u8; 32],
}

impl Review {
    pub fn workflow(&self) -> &Workflow {
        &self.workflow
    }
    pub fn preview(&self) -> &Preview {
        &self.preview
    }
    pub fn rollback(&self) -> bool {
        self.action == Action::Rollback
    }
    pub fn evidence(&self) -> &[u8; 32] {
        &self.evidence
    }
}

impl RunScope {
    /// Restrict native files before any preflight. Derive the exact recovery
    /// plan and its evidence from the same read of a saved revision.
    pub fn review(&self, id: &str, revision: u64, action: Action) -> Result<Review, Refusal> {
        let (info, data) = self.read(id).map_err(|_| Refusal::Unavailable)?;
        if info.revision != revision {
            return Err(Refusal::Stale);
        }
        if data.plan.uses_files() {
            return Err(Refusal::NativeFiles);
        }
        if data
            .records
            .iter()
            .chain(data.rollback.values())
            .any(|r| r.state == State::Unknown)
        {
            return Err(Refusal::UnknownEffects);
        }
        if action == Action::Fresh {
            return Err(Refusal::CannotRecover);
        }
        let evidence = evidence(&info, &data).map_err(|_| Refusal::Unavailable)?;
        let workflow = data.workflow.clone();
        let preview = preview_snapshot(info, data, Some(revision), &action)
            .map_err(|_| Refusal::CannotRecover)?;
        Ok(Review {
            workflow,
            preview,
            action,
            evidence,
        })
    }

    /// Confirm the approved source after the journal has acquired its writer
    /// and before committing the start. No external work may precede that commit.
    pub fn start(
        &self,
        workflow: &Workflow,
        jobs: usize,
        cancel: &AtomicBool,
        confirm: impl FnOnce() -> Result<()>,
        observe: impl Fn(Update<'_>) + Sync,
    ) -> Result<Saved> {
        let data = Snapshot::fresh(workflow.clone())?;
        ensure!(
            !data.plan.uses_files(),
            "native data files require a local run"
        );
        let journal = Journal::create_for(&self.source, &data, Some(cancel), |_, info| {
            self.check(info)?;
            info.check_directory()?;
            confirm()
        })?;
        drive(journal, data, jobs, cancel, &observe, &[])
    }

    /// Recheck the workspace, revision and all retained evidence under the
    /// run's owner lock. Recovery uses the saved workflow even after a human edit.
    pub fn execute(
        &self,
        reviewed: Review,
        jobs: usize,
        cancel: &AtomicBool,
        observe: impl Fn(Update<'_>) + Sync,
    ) -> Result<Saved> {
        let preview = &reviewed.preview;
        let journal = Journal::claim_for(&preview.run_id, preview.revision, cancel)?;
        self.check(&journal.info)?;
        let data = journal.load_scoped()?;
        ensure!(
            !data.plan.uses_files() && evidence(&journal.info, &data)? == reviewed.evidence,
            "saved run evidence changed"
        );
        ensure!(!cancel.load(Ordering::Acquire), "cancelled");
        execute_claimed(journal, data, reviewed.action, jobs, cancel, observe)
    }
}
