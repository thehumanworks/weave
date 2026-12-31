//! Each call owns its state, worker scope and completion channel. The only
//! scheduler transition that makes data available is successful completion.
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

mod inputs;
pub use inputs::{BoundInput, StepInputs};

use crate::{
    adapter,
    decision::{self, Trace},
    model::{OnFailure, Primitive},
    plan::{Binding, Plan, RepeatRole},
    process::{Outcome, Stream},
    storage::Store,
    value::Value,
};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum State {
    #[default]
    Pending,
    Running,
    /// A committed intent outlived its owner. Only an operator can settle it.
    Unknown,
    Succeeded {
        output: Value,
    },
    Failed {
        error: String,
    },
    Blocked {
        error: String,
    },
    /// The port that would have enabled this occurrence was not selected.
    Skipped {
        reason: String,
    },
    /// A start was refused, or a final decision selected feedback at its cap.
    Limited {
        error: String,
    },
    Cancelled,
}

impl State {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Unknown => "unknown",
            Self::Succeeded { .. } => "succeeded",
            Self::Failed { .. } => "failed",
            Self::Blocked { .. } => "blocked",
            Self::Skipped { .. } => "skipped",
            Self::Limited { .. } => "limited",
            Self::Cancelled => "cancelled",
        }
    }

    /// An inactive occurrence completes without publishing a value.
    pub fn ok(&self) -> bool {
        matches!(self, Self::Succeeded { .. } | Self::Skipped { .. })
    }

    /// Text-only output. Use value() for media and for success checks.
    pub fn output(&self) -> Option<&str> {
        self.value().and_then(Value::text)
    }

    pub fn value(&self) -> Option<&Value> {
        if let Self::Succeeded { output } = self {
            Some(output)
        } else {
            None
        }
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Failed { error } | Self::Blocked { error } | Self::Limited { error } => {
                Some(error)
            }
            Self::Cancelled => Some("cancelled"),
            Self::Unknown => Some("outcome unknown. Verify effects and resolve before continuing"),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Record {
    #[serde(flatten)]
    pub state: State,
    pub stderr: String,
    pub elapsed_ms: u64,
    pub attempt: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<Trace>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub success: bool,
    /// Top-level node ID to its publishing step (possibly inside a package).
    pub outputs: BTreeMap<String, String>,
    pub nodes: BTreeMap<String, Record>,
    /// Explicit text/JSON result steps, including those in packages.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub results: Vec<String>,
    pub rollback: BTreeMap<String, Record>,
    /// Successful forward steps without a hook on a rollback path.
    pub uncompensated: Vec<String>,
}

/// Observers must return promptly. Stream chunks are provisional bytes.
pub enum Update<'a> {
    Run(&'a str),
    Status(&'a str, &'a Record),
    Chunk(&'a str, Stream, &'a [u8]),
}

#[derive(Clone)]
pub(crate) struct Run<'a> {
    pub plan: &'a Plan,
    pub records: Vec<Record>,
    running: usize,
    jobs: usize,
}

enum Source {
    Initial(&'static str),
    Active(usize),
    Inactive,
    Waiting { index: usize, conditional: bool },
    Failed(usize),
}

enum Readiness {
    Ready,
    Skip(String),
    Wait,
    Block(usize),
}

enum Dispatch {
    Wait,
    Limited(Vec<usize>),
    Started,
}

impl<'a> Run<'a> {
    pub fn new(plan: &'a Plan, jobs: usize) -> Self {
        Self::restore(plan, jobs, vec![Record::default(); plan.len()])
    }

    pub fn restore(plan: &'a Plan, jobs: usize, records: Vec<Record>) -> Self {
        debug_assert_eq!(records.len(), plan.len());
        Self {
            plan,
            records,
            running: 0,
            jobs: jobs.clamp(1, 32),
        }
    }

    fn resolve(&self, binding: &Binding) -> Source {
        Self::resolved(self.plan, binding, |i| &self.records[i])
    }

    // An exit binding has one candidate per possible round. Earlier choices
    // either take the exit, take feedback, or disable all remaining rounds.
    fn resolved<'r>(
        plan: &Plan,
        binding: &Binding,
        record_at: impl Fn(usize) -> &'r Record,
    ) -> Source {
        if let Binding::Initial(value) = binding {
            return Source::Initial(value);
        }
        for candidate in binding.candidates() {
            let i = candidate.index;
            let record = record_at(i);
            match &record.state {
                State::Skipped { .. } => continue,
                State::Succeeded { .. } => {
                    if candidate.arm.as_ref().is_none_or(|arm| {
                        record
                            .decision
                            .as_ref()
                            .is_some_and(|t| t.selected.contains(arm))
                    }) {
                        return Source::Active(i);
                    }
                }
                State::Pending | State::Running | State::Unknown => {
                    let conditional = candidate.arm.is_some()
                        || (matches!(record.state, State::Pending) && plan.steps[i].may_skip);
                    return Source::Waiting {
                        index: i,
                        conditional,
                    };
                }
                _ => return Source::Failed(i),
            }
        }
        Source::Inactive
    }

    // A required inactive port wins over a failed sibling, in either
    // completion order. Join may discard inactive inputs, never package gates.
    fn readiness(&self, i: usize) -> Readiness {
        let step = &self.plan.steps[i];
        let join = matches!(step.task, Primitive::Join { .. });
        let mut wait = false;
        let mut guard = false;
        let mut failed = None;
        let mut active_join_input = false;
        for (binding, required) in step
            .gates
            .iter()
            .map(|b| (b, true))
            .chain(step.inputs.values().map(|b| (b, !join)))
        {
            match self.resolve(binding) {
                Source::Inactive if required => {
                    // For a loop exit report the last real choice, ignoring
                    // the suffix of inactive occurrences in the static plan.
                    let cause = binding
                        .candidates()
                        .iter()
                        .rev()
                        .find(|c| self.records[c.index].decision.is_some())
                        .unwrap_or(&binding.candidates()[0]);
                    let source = &self.plan.steps[cause.index].id;
                    let reason = match (&cause.arm, &self.records[cause.index].decision) {
                        (Some(arm), Some(trace)) => {
                            let why = trace
                                .reasons
                                .get(arm)
                                .map_or("not selected", String::as_str);
                            format!("{source}.{arm} · {why}")
                        }
                        _ => format!("{source} skipped"),
                    };
                    return Readiness::Skip(reason);
                }
                Source::Inactive => (),
                Source::Active(_) | Source::Initial(_) => active_join_input |= !required,
                Source::Failed(p) => {
                    failed.get_or_insert(p);
                }
                Source::Waiting { conditional, .. } => {
                    wait = true;
                    guard |= conditional && required;
                }
            }
        }
        if let Some(p) = failed
            && !guard
        {
            Readiness::Block(p)
        } else if wait {
            Readiness::Wait
        } else if join && !active_join_input {
            Readiness::Skip("Join has no active inputs".into())
        } else {
            // An active step needs every control dependency to finish too.
            // This includes the closing Decision's whole round. A skipped
            // prerequisite is settled but contributes no data.
            for &p in &step.dependencies {
                match self.records[p].state {
                    State::Succeeded { .. } | State::Skipped { .. } => (),
                    State::Pending | State::Running | State::Unknown => return Readiness::Wait,
                    _ => return Readiness::Block(p),
                }
            }
            Readiness::Ready
        }
    }

    // Attempts count durable start intents, including unknown and failed
    // attempts. Recount from the snapshot so recovery cannot refund credit.
    fn exhausted(&self, i: usize) -> Option<u32> {
        let step = &self.plan.steps[i];
        let limit = step.max_steps?;
        let logical = step.logical_id();
        let spent = self
            .plan
            .steps
            .iter()
            .zip(&self.records)
            .filter(|(s, r)| r.attempt != 0 && s.logical_id() == logical)
            .fold(0u64, |n, (_, r)| n.saturating_add(r.attempt));
        (spent >= u64::from(limit)).then_some(limit)
    }

    fn dispatch(&mut self, i: usize) -> Dispatch {
        if self.running == self.jobs
            || !matches!(self.records[i].state, State::Pending)
            || !matches!(self.readiness(i), Readiness::Ready)
        {
            return Dispatch::Wait;
        }
        if let Some(limit) = self.exhausted(i) {
            self.records[i].state = State::Limited {
                error: format!(
                    "{} reached max_steps {limit}",
                    self.plan.steps[i].logical_id()
                ),
            };
            let mut changed = vec![i];
            changed.extend(self.settle(i + 1, false));
            return Dispatch::Limited(changed);
        }
        self.records[i].begin();
        self.running += 1;
        Dispatch::Started
    }

    pub(crate) fn inputs(&self, i: usize) -> adapter::Inputs<'a> {
        self.plan.steps[i]
            .inputs
            .iter()
            .filter_map(|(port, binding)| {
                let value = match self.resolve(binding) {
                    Source::Active(source) => self.records[source]
                        .state
                        .value()
                        .expect("active source")
                        .clone(),
                    Source::Initial(value) => value.to_owned().into(),
                    _ => return None,
                };
                Some((port.as_str(), value))
            })
            .collect()
    }

    /// Validate stored control results without starting workers or making requests.
    /// A corrupted selection must never enable a different arm on resume.
    pub(crate) fn check_evidence(&self) -> Result<()> {
        for (i, (step, record)) in self.plan.steps.iter().zip(&self.records).enumerate() {
            let value = record.state.value();
            let trace = record.decision.as_ref();
            if value.is_some()
                || trace.is_some()
                || matches!(record.state, State::Unknown | State::Running)
            {
                ensure!(
                    matches!(self.readiness(i), Readiness::Ready),
                    "missing or inactive prerequisite for saved step {}",
                    step.id
                );
            }
            let Primitive::Decision(d) = &step.task else {
                ensure!(
                    trace.is_none(),
                    "unexpected decision evidence for {}",
                    step.id
                );
                if let Some(saved) = value
                    && matches!(step.task, Primitive::Loop { .. } | Primitive::Join { .. })
                {
                    ensure!(
                        saved == &adapter::control_value(&step.task, &self.inputs(i))?,
                        "incorrect saved value for {}",
                        step.id
                    );
                }
                continue;
            };
            if trace.is_none() && value.is_none() {
                continue;
            }
            let trace =
                trace.with_context(|| format!("missing decision evidence for {}", step.id))?;
            let inputs = self.inputs(i);
            let input = inputs.get("in").context("missing decision input")?;
            trace
                .validate(d, input.text().context("expected decision input text")?)
                .with_context(|| format!("invalid saved decision {}", step.id))?;
            if step
                .last_feedback
                .as_ref()
                .is_some_and(|a| trace.selected.contains(a))
            {
                ensure!(
                    matches!(record.state, State::Limited { .. }),
                    "saved feedback exceeds max_iterations for {}",
                    step.id
                );
            } else {
                ensure!(
                    value == Some(input),
                    "saved decision {} must forward its original input",
                    step.id
                );
            }
        }
        Ok(())
    }

    // Also used to reconcile an interrupted decision. Apply the same cap
    // before exposing either the output or the selection to successors.
    pub(crate) fn record_decision(&mut self, i: usize, trace: Trace) {
        let step = &self.plan.steps[i];
        let record = &mut self.records[i];
        debug_assert!(record.state.value().is_some());
        if let Some(arm) = &step.last_feedback
            && trace.selected.contains(arm)
        {
            record.state = State::Limited {
                error: format!("{} selected {arm} at max_iterations", step.id),
            };
        }
        record.decision = Some(trace);
    }

    fn complete(
        &mut self,
        i: usize,
        result: Outcome<Value>,
        trace: Option<Trace>,
        elapsed_ms: u64,
        cancelled: bool,
    ) -> Vec<usize> {
        if !matches!(self.records[i].state, State::Running) {
            return Vec::new();
        }
        self.running -= 1;
        self.records[i].finish(result, elapsed_ms, cancelled);
        if let Some(trace) = trace {
            self.record_decision(i, trace);
        }
        let mut changed = vec![i];
        changed.extend(self.settle(i + 1, cancelled));
        changed
    }

    // A single topological pass propagates exclusions and errors. During
    // cancellation only independent, ready work is itself cancelled.
    pub fn settle(&mut self, first: usize, cancelling: bool) -> Vec<usize> {
        let mut changed = Vec::new();
        for i in first..self.plan.len() {
            if !matches!(self.records[i].state, State::Pending) {
                continue;
            }
            self.records[i].state = match self.readiness(i) {
                Readiness::Skip(reason) => State::Skipped { reason },
                Readiness::Block(p) => State::Blocked {
                    error: format!(
                        "{} {}",
                        self.plan.steps[p].id,
                        self.records[p].state.label()
                    ),
                },
                Readiness::Ready if cancelling => State::Cancelled,
                _ => continue,
            };
            changed.push(i);
        }
        changed
    }

    // Use the same candidates for recovery menus and actual retry. Preserve
    // the exhausted limit so an explicit CLI request can explain the refusal.
    pub(crate) fn retry_targets(&self) -> impl Iterator<Item = (usize, Option<u32>)> {
        self.records
            .iter()
            .enumerate()
            .filter(|(_, r)| matches!(r.state, State::Failed { .. } | State::Cancelled))
            .map(|(i, _)| (i, self.exhausted(i)))
    }

    /// Reopen a failed frontier and its blocked descendants, including control
    /// dependencies introduced by packages. Committed successes never change.
    pub fn retry(&mut self, from: Option<&str>) -> Result<Vec<usize>> {
        ensure!(
            self.records
                .iter()
                .all(|r| !matches!(r.state, State::Pending | State::Running | State::Unknown)),
            "finish interrupted work with resume before retrying"
        );
        let mut exhausted = None;
        let mut reopen = vec![false; self.records.len()];
        for (i, limit) in self.retry_targets() {
            if self.plan.steps[i].in_scope(from) {
                if let Some(limit) = limit {
                    exhausted.get_or_insert((i, limit));
                } else {
                    reopen[i] = true;
                }
            }
        }
        let mut changed = Vec::new();
        for (i, step) in self.plan.steps.iter().enumerate() {
            if matches!(self.records[i].state, State::Blocked { .. }) {
                reopen[i] = step.dependencies.iter().any(|&p| reopen[p]);
            }
            if reopen[i] {
                self.records[i] = Record {
                    attempt: self.records[i].attempt,
                    ..Record::default()
                };
                changed.push(i);
            }
        }
        if changed.is_empty()
            && let Some((i, limit)) = exhausted
        {
            anyhow::bail!(
                "{} reached max_steps {limit}. A fresh run resets the budget",
                self.plan.steps[i].id
            );
        }
        if changed.is_empty()
            && let Some(error) = self
                .plan
                .steps
                .iter()
                .zip(&self.records)
                .find_map(|(s, r)| match &r.state {
                    State::Limited { error } if s.in_scope(from) => Some(error),
                    _ => None,
                })
        {
            anyhow::bail!("{error}. Review the limit and start a new run");
        }
        ensure!(
            !changed.is_empty(),
            "no failed or cancelled step in this selection"
        );
        // A join may still have a failed *other* prerequisite. Re-block it now,
        // even if no more workers will complete in that branch.
        self.settle(0, false);
        Ok(changed)
    }

    // Publish a whole transition or stop dispatch. The storage callback runs
    // synchronously on the scheduler thread, never in a pipe reader.
    pub fn drive(
        &mut self,
        run_id: Option<&str>,
        store: &Store,
        cancel: &AtomicBool,
        observe: &(impl Fn(Update<'_>) + Sync),
        mut commit: impl FnMut(&str, &[usize], &[Record]) -> Result<()>,
    ) -> Result<()> {
        let plan = self.plan;
        let mut publish = |action: &str, changed: &[usize], records: &[Record]| -> Result<()> {
            if changed.is_empty() {
                return Ok(());
            }
            if let Err(err) = commit(action, changed, records) {
                // No worker can start a successor. Drain the scoped workers
                // before releasing the run lock. Uncommitted outcomes are unknown.
                cancel.store(true, Ordering::Relaxed);
                return Err(err);
            }
            for &i in changed {
                observe(Update::Status(&plan.steps[i].id, &records[i]));
            }
            Ok(())
        };
        thread::scope(|scope| {
            let (send, receive) = mpsc::channel();
            loop {
                for (i, step) in plan.steps.iter().enumerate() {
                    if cancel.load(Ordering::Relaxed) {
                        let changed = self.settle(0, true);
                        publish("cancel", &changed, &self.records)?;
                        break;
                    }
                    match self.dispatch(i) {
                        Dispatch::Wait => continue,
                        Dispatch::Limited(changed) => {
                            publish("limit", &changed, &self.records)?;
                            continue;
                        }
                        Dispatch::Started => (),
                    }
                    publish("start", &[i], &self.records)?;
                    let inputs = self.inputs(i);
                    let invocation = adapter::Invocation {
                        run_id,
                        step: &step.id,
                        attempt: self.records[i].attempt,
                    };
                    let tx = send.clone();
                    let launch = thread::Builder::new().spawn_scoped(scope, move || {
                        let started = Instant::now();
                        // A failed worker must still deliver one terminal transition.
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            if let Primitive::Decision(config) = &step.task {
                                let value = &inputs["in"];
                                let text = value.text().expect("decision on text or JSON");
                                return match decision::evaluate(config, text, cancel) {
                                    Ok(trace) => (
                                        Outcome {
                                            stdout: Ok(value.clone()),
                                            stderr: String::new(),
                                        },
                                        Some(trace),
                                    ),
                                    Err(error) => (failure(format!("{error:#}")), None),
                                };
                            }
                            let output = invocation.execute(
                                step,
                                &inputs,
                                store,
                                cancel,
                                |stream, bytes| observe(Update::Chunk(&step.id, stream, bytes)),
                            );
                            (output, None)
                        }))
                        .unwrap_or_else(|_| (failure("worker panicked".into()), None));
                        let _ = tx.send((i, result, started.elapsed().as_millis() as u64));
                    });
                    if let Err(error) = launch {
                        send.send((
                            i,
                            (failure(format!("cannot start worker: {error}")), None),
                            0,
                        ))
                        .unwrap();
                    }
                }
                if self.running == 0 {
                    ensure!(
                        !self
                            .records
                            .iter()
                            .any(|r| matches!(r.state, State::Pending)),
                        "inconsistent run has waiting steps but no enabled worker"
                    );
                    return Ok(());
                }
                let (i, (result, trace), ms) = receive.recv().expect("one outcome per worker");
                let changed = self.complete(i, result, trace, ms, cancel.load(Ordering::Relaxed));
                publish("finish", &changed, &self.records)?;
            }
        })
    }
}

impl Report {
    // A blocked message captures the first observed failure. More parents
    // can fail later. Include package gates and round control dependencies
    // as in readiness, without treating an inactive (skipped) arm as failed.
    pub(crate) fn blocked_by<'a>(
        &'a self,
        plan: &'a Plan,
        step: &'a crate::plan::Step,
    ) -> impl Iterator<Item = usize> + 'a {
        step.dependencies.iter().copied().filter(|&i| {
            matches!(
                self.nodes[&plan.steps[i].id].state,
                State::Failed { .. }
                    | State::Limited { .. }
                    | State::Blocked { .. }
                    | State::Cancelled
            )
        })
    }

    /// Use the scheduler's binding resolver against the evidence in a saved
    /// report. Never copy an output, prompt, reason string or process log.
    pub(crate) fn describe_steps(
        &self,
        plan: &Plan,
        offset: usize,
        limit: usize,
    ) -> Vec<serde_json::Value> {
        use serde_json::json;
        let mut views = plan.describe_steps(offset, limit);
        let record = |i: usize| &self.nodes[&plan.steps[i].id];
        for (step, view) in plan.steps.iter().skip(offset).zip(&mut views) {
            let rec = &self.nodes[&step.id];
            view["status"] = json!(rec.state.label());
            view["attempt"] = json!(rec.attempt);
            view["elapsed_ms"] = json!(rec.elapsed_ms);
            if let Some(trace) = &rec.decision {
                view["selected"] = json!(trace.selected);
                view["scores"] = json!(trace.scores);
            }
            let resolve = |binding: &Binding| match Run::resolved(plan, binding, record) {
                Source::Initial(_) => json!({"status":"initial"}),
                Source::Active(i) => json!({"status":"available","source":plan.steps[i].id}),
                Source::Inactive => json!({"status":"inactive"}),
                Source::Waiting { .. } => json!({"status":"waiting"}),
                Source::Failed(i) => {
                    json!({"status":record(i).state.label(),"source":plan.steps[i].id})
                }
            };
            view["input_status"] = json!(
                step.inputs
                    .iter()
                    .map(|(key, binding)| (key, resolve(binding)))
                    .collect::<BTreeMap<_, _>>()
            );
            view["gate_status"] = json!(step.gates.iter().map(resolve).collect::<Vec<_>>());
            if matches!(rec.state, State::Blocked { .. }) {
                view["blocked_by"] = json!(
                    self.blocked_by(plan, step)
                        .map(|i| &plan.steps[i].id)
                        .collect::<Vec<_>>()
                );
            }
            if let Some(undo) = self.rollback.get(&step.id) {
                view["rollback"] = json!({"status":undo.state.label(),"attempt":undo.attempt,"elapsed_ms":undo.elapsed_ms});
            }
        }
        views
    }
}

impl Report {
    pub(crate) fn from_records(plan: &Plan, records: Vec<Record>) -> Self {
        let mut latest = BTreeMap::new();
        for (step, record) in plan.steps.iter().zip(&records) {
            // A blocked or unused suffix must not hide the value, failure or
            // limit that actually ended the loop. Without an active occurrence
            // report where the node was first prevented from running.
            let id = latest.entry(step.logical_id()).or_insert(step.id.as_str());
            if !matches!(
                record.state,
                State::Skipped { .. } | State::Pending | State::Blocked { .. }
            ) {
                *id = &step.id;
            }
        }
        let outputs = plan
            .outputs
            .iter()
            .map(|(name, &i)| {
                let step = &plan.steps[i];
                let id = if step.repeat == Some(RepeatRole::FinalEnd) {
                    step.id.as_str()
                } else {
                    latest[&step.logical_id()]
                };
                (name.clone(), id.to_owned())
            })
            .collect();
        Self {
            success: records.iter().all(|r| r.state.ok()),
            results: plan
                .steps
                .iter()
                .filter(|s| s.task.is_result() && s.repeat != Some(RepeatRole::Internal))
                .map(|s| s.id.clone())
                .collect(),
            outputs,
            nodes: plan
                .steps
                .iter()
                .map(|s| s.id.clone())
                .zip(records)
                .collect(),
            rollback: BTreeMap::new(),
            uncompensated: Vec::new(),
        }
    }
}

impl Record {
    /// Shared plain-text detail for a live update, saved run or editor inspector.
    pub fn routing_summary(&self) -> Option<String> {
        if let State::Skipped { reason } = &self.state {
            return Some(reason.clone());
        }
        let trace = self.decision.as_ref()?;
        let selected = if trace.selected.is_empty() {
            "none".into()
        } else {
            trace.selected.join(", ")
        };
        let mut lines = vec![format!("Selected {selected}")];
        for (arm, reason) in &trace.reasons {
            let score = trace
                .scores
                .get(arm)
                .map_or_else(String::new, |n| format!(" {n}"));
            lines.push(format!("{arm}{score} · {reason}"));
        }
        Some(lines.join("\n"))
    }

    pub(crate) fn begin(&mut self) {
        *self = Self {
            attempt: self.attempt + 1,
            state: State::Running,
            ..Self::default()
        };
    }

    pub(crate) fn finish(&mut self, result: Outcome<Value>, elapsed_ms: u64, cancelled: bool) {
        // A worker can deliver a successful result just before a sibling is
        // stopped. Preserve this evidence for retry and compensation.
        self.state = match result.stdout {
            Ok(output) => State::Succeeded { output },
            Err(_) if cancelled => State::Cancelled,
            Err(error) => State::Failed { error },
        };
        self.stderr = result.stderr;
        self.elapsed_ms = elapsed_ms;
    }
}

impl Plan {
    /// Execute in memory. Use [`crate::recovery::start`] for recovery or automatic rollback.
    pub fn run(
        &self,
        jobs: usize,
        cancel: &AtomicBool,
        observe: impl Fn(Update<'_>) + Sync,
    ) -> Result<Report> {
        self.run_at(None, jobs, cancel, observe)
    }

    /// Protect the source of an ephemeral run when a workflow path is known.
    pub fn run_at(
        &self,
        file: Option<&std::path::Path>,
        jobs: usize,
        cancel: &AtomicBool,
        observe: impl Fn(Update<'_>) + Sync,
    ) -> Result<Report> {
        self.check_at(file)?;
        ensure!(
            self.on_failure == OnFailure::Keep,
            "ephemeral execution cannot perform automatic rollback. Use a saved run or set on_failure to keep"
        );
        let mut run = Run::new(self, jobs);
        let store = if self.steps.iter().any(|step| step.task.output().is_media()) {
            Store::temporary()?
        } else {
            Store::NoMedia
        };
        run.drive(None, &store, cancel, &observe, |_, _, _| Ok(()))?;
        Ok(Report::from_records(self, run.records))
    }
}

fn failure(error: String) -> Outcome<Value> {
    Outcome {
        stdout: Err(error),
        stderr: String::new(),
    }
}

#[cfg(test)]
mod conformance;

#[cfg(test)]
mod control;
