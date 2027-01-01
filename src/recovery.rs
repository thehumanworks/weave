//! The durable boundary around the scheduler. Commands always target a
//! validated snapshot. No journal transaction survives across a child process.
mod activity;
pub mod delivery;
#[cfg(test)]
mod delivery_schedule;
mod journal;
mod local;
mod review;
mod scoped;
pub use activity::{Activity, TriggerRun};
pub use review::{Inspection, ReviewedAction};
pub use scoped::{Refusal, Review};

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    adapter::{self, Invocation},
    engine::{Record, Report, Run, State, Update},
    model::{OnFailure, Primitive, ServiceTier, Workflow},
    plan::Plan,
    value::{Transfer, Value},
};
use journal::Journal;
pub use journal::{RunScope, forget, history, list, show};
pub use local::JournalPin;

/// An edit or another owner advanced a saved run. Terminal clients can
/// offer a short refresh hint without matching human-readable diagnostics.
#[derive(Debug)]
pub struct StaleRevision(String);

impl std::fmt::Display for StaleRevision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StaleRevision {}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Running,
    Interrupted,
    Succeeded,
    Failed,
    Cancelled,
    RollingBack,
    RollbackInterrupted,
    RollbackFailed,
    RolledBack,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Interrupted => "interrupted",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::RollingBack => "rolling_back",
            Self::RollbackInterrupted => "rollback_interrupted",
            Self::RollbackFailed => "rollback_failed",
            Self::RolledBack => "rolled_back",
        }
    }

    fn rollback(self) -> bool {
        matches!(
            self,
            Self::RollingBack | Self::RollbackInterrupted | Self::RollbackFailed | Self::RolledBack
        )
    }

    fn forward(records: &[Record]) -> Self {
        if records
            .iter()
            .any(|r| matches!(r.state, State::Running | State::Pending | State::Unknown))
        {
            Self::Running
        } else if records.iter().any(|r| matches!(r.state, State::Cancelled)) {
            Self::Cancelled
        } else if records.iter().all(|r| r.state.ok()) {
            Self::Succeeded
        } else {
            Self::Failed
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Summary {
    pub run_id: String,
    pub revision: u64,
    pub source: PathBuf,
    pub cwd: PathBuf,
    #[serde(skip)]
    identity: String,
    pub created: i64,
    pub status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger: Option<delivery::Origin>,
    #[serde(skip)]
    sample: Option<[u8; 32]>,
}

#[derive(Debug, Serialize)]
pub struct Saved {
    #[serde(flatten)]
    pub info: Summary,
    #[serde(flatten)]
    pub report: Report,
    #[serde(skip)]
    pub workflow: Workflow,
    #[serde(skip)]
    pub plan: Plan,
    can_rollback: bool,
    #[serde(skip)]
    retryable: Vec<usize>,
}

impl Saved {
    /// A successful automatic rollback still means the forward run failed.
    /// Only a request to roll back has rollback completion as its goal.
    pub fn operation_succeeded(&self, rollback: bool) -> bool {
        if rollback {
            self.info.status == Status::RolledBack
        } else {
            self.report.success
        }
    }

    /// Project saved evidence against this run's own expanded plan.
    pub fn describe_steps(&self, offset: usize, limit: usize) -> Vec<serde_json::Value> {
        self.report.describe_steps(&self.plan, offset, limit)
    }

    pub fn matches_workflow(&self, workflow: &Workflow) -> bool {
        delivery::matches(self, workflow)
    }

    pub fn can_rollback(&self) -> bool {
        self.can_rollback
    }

    pub fn can_retry(&self, from: Option<&str>) -> bool {
        self.plan.check_inputs().is_ok()
            && self
                .retryable
                .iter()
                .any(|&i| self.plan.steps[i].in_scope(from))
    }

    /// Exact occurrences offered for selective retry in this snapshot.
    pub fn retryable_steps(&self) -> impl Iterator<Item = &str> {
        let valid = self.plan.check_inputs().is_ok();
        self.retryable
            .iter()
            .filter(move |_| valid)
            .map(|&i| self.plan.steps[i].id.as_str())
    }

    /// Resolve each blocked occurrence to its failed inputs in plan order.
    /// A topological pass deduplicates shared causes even in a dense diamond.
    /// Keep just the links for inspection once the full plan is dropped.
    pub fn failed_inputs(&self) -> BTreeMap<String, Vec<Arc<str>>> {
        let mut roots: Vec<BTreeSet<usize>> = Vec::new();
        let mut links = BTreeMap::new();
        let mut names = BTreeMap::new();
        for (i, step) in self.plan.steps.iter().enumerate() {
            let mut sources = BTreeSet::new();
            match self.report.nodes[&step.id].state {
                State::Failed { .. } | State::Cancelled | State::Limited { .. } => {
                    sources.insert(i);
                    names.insert(i, Arc::from(step.id.as_str()));
                }
                State::Blocked { .. } => {
                    for p in self.report.blocked_by(&self.plan, step) {
                        sources.extend(&roots[p]);
                    }
                    if !sources.is_empty() {
                        links.insert(
                            step.id.clone(),
                            sources.iter().map(|i| Arc::clone(&names[i])).collect(),
                        );
                    }
                }
                _ => (),
            }
            roots.push(sources);
        }
        links
    }

    pub fn failed_hook(&self) -> Option<&str> {
        failed_hook(&self.report.rollback)
    }
}

fn failed_hook(rollback: &BTreeMap<String, Record>) -> Option<&str> {
    rollback
        .iter()
        .find_map(|(step, r)| matches!(r.state, State::Failed { .. }).then_some(step.as_str()))
}

#[derive(Debug, Serialize)]
pub struct Event {
    pub revision: u64,
    pub action: String,
    pub step: String,
    pub phase: String,
    pub record: Record,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Retry(Option<String>),
    Fresh,
    Resume,
    Rollback,
}

pub enum Resolution {
    Failed,
    Output(PathBuf),
    Undone,
}

/// Node IDs are arbitrary. Show the actual tool before approving a retry.
#[derive(Debug, Serialize)]
pub struct PreviewCommand {
    pub kind: &'static str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub template: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<ServiceTier>,
    pub instruction: String,
}

impl PreviewCommand {
    pub fn heading(&self, step: &str) -> String {
        let mut heading = step.to_owned();
        if self.kind != step {
            heading.push_str(" · ");
            heading.push_str(self.kind);
        }
        if self.template {
            heading.push_str(" · template");
        }
        if let Some(model) = &self.model {
            heading.push_str(" · ");
            heading.push_str(model);
        }
        if let Some(effort) = &self.effort {
            heading.push_str(" · effort ");
            heading.push_str(effort);
        }
        if let Some(tier) = self.service_tier {
            heading.push_str(" · tier ");
            heading.push_str(tier.label());
        }
        heading
    }
}

#[derive(Debug, Serialize)]
pub struct Preview {
    pub run_id: String,
    pub revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger: Option<delivery::Origin>,
    pub execute: Vec<String>,
    /// A subset of execute that can be skipped by routing or an early exit.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub conditional: Vec<String>,
    pub kept: Vec<String>,
    pub blocked: Vec<String>,
    pub uncompensated: Vec<String>,
    pub commands: BTreeMap<String, PreviewCommand>,
    pub skipped: Vec<String>,
    pub retained_failures: Vec<String>,
    pub retrying_undo: Option<String>,
    pub on_failure: OnFailure,
    pub undo_if_failed: BTreeMap<String, String>,
    pub cwd: PathBuf,
    pub source: PathBuf,
}

struct Snapshot {
    workflow: Workflow,
    plan: Plan,
    records: Vec<Record>,
    rollback: BTreeMap<String, Record>,
}

impl Snapshot {
    fn fresh(workflow: Workflow) -> Result<Self> {
        let plan = workflow.validate()?;
        let records = vec![Record::default(); plan.len()];
        Ok(Self {
            workflow,
            plan,
            records,
            rollback: BTreeMap::new(),
        })
    }

    fn unknown(&self) -> bool {
        self.records
            .iter()
            .chain(self.rollback.values())
            .any(|r| matches!(r.state, State::Unknown | State::Running))
    }

    fn uncovered(&self) -> Vec<String> {
        self.plan
            .steps
            .iter()
            .zip(&self.records)
            .filter(|(s, r)| {
                r.state.value().is_some() && s.task.compensate().is_none() && s.needs_undo()
            })
            .map(|(s, _)| s.id.clone())
            .collect()
    }

    fn can_rollback(&self, status: Status) -> bool {
        !matches!(
            status,
            Status::Running | Status::RollingBack | Status::RolledBack
        ) && !self.unknown()
            && !self.undo_order().is_empty()
    }

    fn saved(mut self, info: Summary) -> Saved {
        let can_rollback = self.can_rollback(info.status);
        let retryable =
            if matches!(info.status, Status::Failed | Status::Cancelled) && !self.unknown() {
                self.with_run(1, |run| {
                    run.retry_targets()
                        .filter_map(|(i, limit)| limit.is_none().then_some(i))
                        .collect()
                })
            } else {
                Vec::new()
            };
        if info.status.rollback() {
            for i in self.undo_order() {
                self.rollback
                    .entry(self.plan.steps[i].id.clone())
                    .or_default();
            }
        }
        let uncovered = if info.status.rollback()
            || (info.status == Status::Failed && self.plan.on_failure == OnFailure::Rollback)
        {
            self.uncovered()
        } else {
            Vec::new()
        };
        let mut report = Report::from_records(&self.plan, self.records);
        report.success = info.status == Status::Succeeded;
        report.rollback = self.rollback;
        report.uncompensated = uncovered;
        Saved {
            info,
            report,
            workflow: self.workflow,
            plan: self.plan,
            can_rollback,
            retryable,
        }
    }

    // Borrow the validated topology while moving potentially large retained
    // outputs into the scheduler. A failed transition discards this view.
    fn with_run<T>(&mut self, jobs: usize, f: impl FnOnce(&mut Run<'_>) -> T) -> T {
        let mut run = Run::restore(&self.plan, jobs, std::mem::take(&mut self.records));
        let result = f(&mut run);
        self.records = run.records;
        result
    }

    // Hash retained media once before accepting a recovery command. An
    // unrelated branch, a preview or a fresh run must not need the old bytes.
    fn verify_inputs(&self, journal: &Journal, action: &Action, cancel: &AtomicBool) -> Result<()> {
        let undo = matches!(action, Action::Rollback);
        let mut needed = Vec::new();
        if !undo {
            for (step, record) in self.plan.steps.iter().zip(&self.records) {
                if matches!(record.state, State::Pending) {
                    needed.extend(
                        step.inputs
                            .values()
                            .flat_map(|binding| binding.candidates().iter().map(|c| c.index)),
                    );
                }
            }
        }
        if undo || self.plan.on_failure == OnFailure::Rollback {
            needed.extend(self.undo_order());
        }
        let store = journal.store();
        let mut checked = BTreeSet::new();
        for i in needed {
            if let Some(Value::Media(media)) = self.records[i].state.value()
                && checked.insert(media)
            {
                store.verify(media,cancel).with_context(||format!("cannot verify retained media from {}. Restore the saved artifact or start a fresh run",self.plan.steps[i].id))?;
            }
        }
        Ok(())
    }

    fn undo_order(&self) -> Vec<usize> {
        undo_order(&self.plan, &self.records, &self.rollback)
    }
}

// Reverse the complete topology *before* filtering. Dependencies through
// unhooked steps and package gates still impose an ordering.
fn undo_order(plan: &Plan, records: &[Record], rollback: &BTreeMap<String, Record>) -> Vec<usize> {
    (0..plan.len())
        .rev()
        .filter(|&i| {
            let step = &plan.steps[i];
            records[i].state.value().is_some()
                && step.task.compensate().is_some()
                && rollback
                    .get(&step.id)
                    .is_none_or(|r| r.state.value().is_none())
        })
        .collect()
}

pub fn start(
    file: &Path,
    workflow: &Workflow,
    jobs: usize,
    cancel: &AtomicBool,
    observe: impl Fn(Update<'_>) + Sync,
) -> Result<Saved> {
    let data = Snapshot::fresh(workflow.clone())?;
    let journal = Journal::create(file, &data)?;
    drive(journal, data, jobs, cancel, &observe, &[])
}

// Preview and execution use the same guards and the actual scheduler
// transition. Only execution has a journal writer and can publish the result.
fn prepare(info: &Summary, data: &mut Snapshot, action: &Action) -> Result<Vec<usize>> {
    info.check_directory()?;
    let status = info.status;
    ensure!(
        !matches!(status, Status::Running | Status::RollingBack),
        "run {} is busy",
        info.run_id
    );
    ensure!(
        !data.unknown(),
        "outcome unknown. Verify that orphaned processes have stopped, then use weave resolve"
    );
    if !matches!(action, Action::Rollback) {
        data.plan.check_at(Some(&info.source))?;
    }
    match action {
        Action::Fresh => {
            data.records.fill(Record::default());
            data.rollback.clear();
        }
        Action::Retry(from) => {
            ensure!(
                !status.rollback(),
                "rollback has started. Use retry --all for a new run"
            );
            return data.with_run(1, |run| run.retry(from.as_deref()));
        }
        Action::Resume => {
            ensure!(
                status == Status::Interrupted,
                "only an interrupted forward run can resume"
            );
        }
        Action::Rollback => {
            ensure!(
                data.can_rollback(status),
                "no remaining compensation hooks for successful steps"
            );
            // An operator can abandon unstarted work after a crash. Never
            // force a new forward effect just to undo a completed one.
            if status == Status::Interrupted {
                return data.with_run(1, |run| Ok(run.settle(0, true)));
            }
        }
    }
    Ok(Vec::new())
}

pub fn preview(id: &str, revision: Option<u64>, action: &Action) -> Result<Preview> {
    let (info, data) = journal::read(id)?;
    preview_snapshot(info, data, revision, action)
}

fn preview_snapshot(
    info: Summary,
    mut data: Snapshot,
    revision: Option<u64>,
    action: &Action,
) -> Result<Preview> {
    info.expect(revision)?;
    let changed = prepare(&info, &mut data, action)?;
    let undo = matches!(action, Action::Rollback);
    let mut result = Preview {
        run_id: info.run_id,
        revision: info.revision,
        trigger: info.trigger,
        cwd: info.cwd,
        source: info.source,
        skipped: if undo {
            changed
                .iter()
                .map(|&i| data.plan.steps[i].id.clone())
                .collect()
        } else {
            Vec::new()
        },
        on_failure: data.plan.on_failure,
        retained_failures: Vec::new(),
        retrying_undo: failed_hook(&data.rollback).map(str::to_owned),
        undo_if_failed: BTreeMap::new(),
        execute: Vec::new(),
        conditional: Vec::new(),
        kept: Vec::new(),
        blocked: Vec::new(),
        commands: BTreeMap::new(),
        uncompensated: if undo { data.uncovered() } else { Vec::new() },
    };
    let selected = if undo {
        data.undo_order()
    } else {
        data.records
            .iter()
            .enumerate()
            .filter(|(_, r)| matches!(r.state, State::Pending))
            .map(|(i, _)| i)
            .collect()
    };
    for i in selected {
        let step = &data.plan.steps[i];
        let command = if undo {
            PreviewCommand {
                kind: "shell",
                template: false,
                model: None,
                effort: None,
                service_tier: None,
                instruction: step.task.compensate().expect("hook selected").to_owned(),
            }
        } else {
            PreviewCommand {
                kind: step.task.kind(),
                template: step.task.is_template(),
                model: step.task.model().map(str::to_owned),
                effort: step.task.effort().map(str::to_owned),
                service_tier: step.task.agent().and_then(|a| a.service_tier),
                instruction: match &step.task {
                    Primitive::Decision(_) | Primitive::Join { .. } | Primitive::Loop { .. } => {
                        serde_json::to_string(&step.task)?
                    }
                    Primitive::FileInput(input) => {
                        format!("read {} {:?}", input.format.name(), input.path)
                    }
                    t if t.is_writer() => match t.destination() {
                        Some(path) => {
                            let op = if t.overwrite() { "replace" } else { "create" };
                            format!("{op} {} {path:?}", t.output().name())
                        }
                        None => format!("result {}", t.output().name()),
                    },
                    t => t.instruction().to_owned(),
                },
            }
        };
        result.commands.insert(step.id.clone(), command);
        if !undo && step.may_skip {
            result.conditional.push(step.id.clone());
        }
        result.execute.push(step.id.clone());
    }
    for (step, record) in data.plan.steps.iter().zip(&data.records) {
        if !undo
            && data.plan.on_failure == OnFailure::Rollback
            && matches!(record.state, State::Pending | State::Succeeded { .. })
            && let Some(command) = step.task.compensate()
        {
            result
                .undo_if_failed
                .insert(step.id.clone(), command.to_owned());
        }
        if !undo
            && matches!(
                record.state,
                State::Failed { .. } | State::Limited { .. } | State::Cancelled
            )
        {
            result.retained_failures.push(step.id.clone());
        } else if matches!(record.state, State::Blocked { .. }) {
            result.blocked.push(step.id.clone());
        } else if !undo && matches!(record.state, State::Skipped { .. }) {
            result.skipped.push(step.id.clone());
        } else if !undo && record.state.value().is_some() {
            result.kept.push(step.id.clone());
        }
    }
    Ok(result)
}

pub fn execute(
    id: &str,
    revision: Option<u64>,
    action: Action,
    jobs: usize,
    cancel: &AtomicBool,
    observe: impl Fn(Update<'_>) + Sync,
) -> Result<Saved> {
    let journal = Journal::claim(id, revision)?;
    let data = journal.load()?;
    execute_claimed(journal, data, action, jobs, cancel, observe)
}

fn execute_claimed(
    mut journal: Journal,
    mut data: Snapshot,
    action: Action,
    jobs: usize,
    cancel: &AtomicBool,
    observe: impl Fn(Update<'_>) + Sync,
) -> Result<Saved> {
    let changed = prepare(&journal.info, &mut data, &action)?;
    data.verify_inputs(&journal, &action, cancel)?;
    match action {
        Action::Fresh => {
            let parent = &journal.info;
            journal = Journal::create_for(&parent.source, &data, None, |tx, info| {
                delivery::replay(tx, parent, info)
            })?;
        }
        // A retry of an already frozen rollback changes nothing until its
        // next intent commits. Keep the previous hook verifiable through a
        // failed commit, cancellation or crash in this window.
        Action::Rollback if journal.info.status.rollback() => {}
        Action::Rollback => journal.forward(
            Status::RollingBack,
            "rollback",
            &data.plan,
            &data.records,
            &changed,
        )?,
        Action::Retry(_) | Action::Resume => {
            let name = if action == Action::Resume {
                "resume"
            } else {
                "retry"
            };
            journal.forward(Status::Running, name, &data.plan, &data.records, &changed)?;
        }
    }
    drive(journal, data, jobs, cancel, &observe, &changed)
}

fn drive(
    mut journal: Journal,
    mut data: Snapshot,
    jobs: usize,
    cancel: &AtomicBool,
    observe: &(impl Fn(Update<'_>) + Sync),
    changed: &[usize],
) -> Result<Saved> {
    let id = journal.info.run_id.clone();
    let store = journal.store();
    observe(Update::Run(&id));
    for &i in changed {
        observe(Update::Status(&data.plan.steps[i].id, &data.records[i]));
    }
    let stopped = || format!("run {id} stopped. Inspect its saved state");
    if !journal.info.status.rollback() {
        data.with_run(jobs, |run| {
            let plan = run.plan;
            let mut new_failure = false;
            run.drive(
                Some(&id),
                &store,
                cancel,
                observe,
                |action, changed, records| {
                    // Retained failures block their dependants, but must not undo
                    // a successful repair of a different branch.
                    new_failure |= changed.iter().any(|&i| {
                        matches!(
                            records[i].state,
                            State::Failed { .. } | State::Limited { .. }
                        )
                    });
                    let mut status = Status::forward(records);
                    if new_failure
                        && status != Status::Running
                        && plan.on_failure == OnFailure::Rollback
                        && !cancel.load(Ordering::Relaxed)
                        && !undo_order(plan, records, &BTreeMap::new()).is_empty()
                    {
                        // Freeze forward work atomically with the last outcome.
                        status = Status::RollingBack;
                    }
                    journal.forward(status, action, plan, records, changed)
                },
            )
        })
        .with_context(stopped)?;
    }
    if journal.info.status.rollback() {
        compensate(&mut journal, &mut data, cancel, observe).with_context(stopped)?;
    }
    Ok(data.saved(journal.info))
}

fn compensate(
    journal: &mut Journal,
    data: &mut Snapshot,
    cancel: &AtomicBool,
    observe: &(impl Fn(Update<'_>) + Sync),
) -> Result<()> {
    let order = data.undo_order();
    for (n, &i) in order.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            if journal.info.status == Status::RollingBack {
                journal.rollback(Status::RollbackInterrupted, "stop", None)?;
            }
            break;
        }
        let step = &data.plan.steps[i];
        let name = format!("rollback:{}", step.id);
        let record = data.rollback.entry(step.id.clone()).or_default();
        record.begin();
        journal.rollback(Status::RollingBack, "start", Some((&step.id, record)))?;
        observe(Update::Status(&name, record));
        let invocation = Invocation {
            run_id: Some(&journal.info.run_id),
            step: &step.id,
            attempt: record.attempt,
        };
        let start = Instant::now();
        let result = invocation.undo(
            &step.task,
            data.records[i]
                .state
                .value()
                .expect("only successful steps have hooks to run"),
            &journal.store(),
            cancel,
            |stream, bytes| observe(Update::Chunk(&name, stream, bytes)),
        );
        record.finish(
            result,
            start.elapsed().as_millis() as u64,
            cancel.load(Ordering::Relaxed),
        );
        let status = match record.state {
            State::Cancelled => {
                // An interrupted hook may already have undone the effect.
                // Permit confirmation before continuing, never force a replay.
                record.state = State::Unknown;
                Status::RollbackInterrupted
            }
            State::Succeeded { .. } if n + 1 == order.len() => Status::RolledBack,
            State::Succeeded { .. } => Status::RollingBack,
            _ => Status::RollbackFailed,
        };
        journal.rollback(status, "finish", Some((&step.id, record)))?;
        observe(Update::Status(&name, record));
        if status != Status::RollingBack {
            break;
        }
    }
    Ok(())
}

pub fn resolve(id: &str, revision: u64, step: &str, decision: Resolution) -> Result<Saved> {
    let journal = Journal::claim(id, Some(revision))?;
    let data = journal.load()?;
    resolve_claimed(journal, data, step, decision)
}

fn resolve_claimed(
    mut journal: Journal,
    mut data: Snapshot,
    step: &str,
    decision: Resolution,
) -> Result<Saved> {
    let i = data
        .plan
        .steps
        .iter()
        .position(|s| s.id == step)
        .context("unknown step name")?;
    let failed = || State::Failed {
        error: "operator marked the interrupted attempt failed".into(),
    };
    if journal.info.status.rollback() {
        let record = data
            .rollback
            .get_mut(step)
            .context("no rollback attempt for this step")?;
        // A hook can apply an effect and then report an error (even when
        // only its output was malformed). An operator who verified the
        // effect can confirm it instead of invoking the hook twice.
        let confirmed =
            matches!(record.state, State::Failed { .. }) && matches!(decision, Resolution::Undone);
        ensure!(
            matches!(record.state, State::Unknown) || confirmed,
            "only unknown attempts or verified failed hooks can be resolved"
        );
        record.state = match decision {
            Resolution::Failed => failed(),
            Resolution::Undone => State::Succeeded { output: "".into() },
            Resolution::Output(_) => bail!("use --undone or --failed for a compensation hook"),
        };
        let status = if record.state.value().is_none() {
            Status::RollbackFailed
        } else if data.undo_order().is_empty() {
            Status::RolledBack
        } else {
            Status::RollbackInterrupted
        };
        journal.rollback(status, "resolve", Some((step, &data.rollback[step])))?;
    } else {
        ensure!(
            matches!(data.records[i].state, State::Unknown),
            "only unknown attempts can be resolved"
        );
        let changed = data.with_run(1, |run| {
            let mut trace = None;
            run.records[i].state = match decision {
                Resolution::Failed => failed(),
                Resolution::Output(path) => {
                    journal.check_evidence(&path)?;
                    let task = &run.plan.steps[i].task;
                    let inputs = run.inputs(i);
                    let store = journal.store();
                    let cancel = AtomicBool::new(false);
                    let transfer = Transfer::new(&store, task, &cancel);
                    let output = match task {
                        Primitive::Decision(config) => {
                            let input = inputs
                                .get("in")
                                .context("decision has no committed input")?;
                            let proof = transfer.read(&path, crate::model::DataType::Json)?;
                            trace = Some(crate::decision::evidence(
                                config,
                                input.text().context("expected decision input text")?,
                                proof.text().context("expected JSON evidence")?,
                            )?);
                            input.clone()
                        }
                        Primitive::Loop { .. } | Primitive::Join { .. } => {
                            let value = adapter::control_value(task, &inputs)?;
                            transfer.confirm(&path, &value)?;
                            value
                        }
                        t if t.is_writer() => {
                            let source =
                                inputs.get("in").context("writer has no committed input")?;
                            transfer.confirm(&path, source)?;
                            source.clone()
                        }
                        Primitive::TextInput { .. } | Primitive::JsonInput { .. } => {
                            let literal = Value::from(task.instruction());
                            transfer.confirm(&path, &literal)?;
                            literal
                        }
                        _ => transfer.read(&path, task.output())?,
                    };
                    adapter::check_output(task, &output)?;
                    State::Succeeded { output }
                }
                Resolution::Undone => bail!("use --output or --failed for a forward step"),
            };
            if let Some(trace) = trace {
                run.record_decision(i, trace);
            }
            let mut changed = vec![i];
            changed.extend(run.settle(i + 1, false));
            Ok(changed)
        })?;
        let status = match Status::forward(&data.records) {
            Status::Running => Status::Interrupted,
            status => status,
        };
        journal.forward(status, "resolve", &data.plan, &data.records, &changed)?;
    }
    Ok(data.saved(journal.info))
}

#[cfg(test)]
mod conformance;
