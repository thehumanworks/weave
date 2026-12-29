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

use serde::Serialize;

use crate::{
    adapter,
    plan::Plan,
    process::{Outcome, Stream},
};

#[derive(Clone, Debug, Default, Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum State {
    #[default]
    Pending,
    Running,
    Succeeded {
        output: String,
    },
    Failed {
        error: String,
    },
    Blocked {
        error: String,
    },
    Cancelled,
}

impl State {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Succeeded { .. } => "succeeded",
            Self::Failed { .. } => "failed",
            Self::Blocked { .. } => "blocked",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn output(&self) -> Option<&str> {
        if let Self::Succeeded { output } = self {
            Some(output)
        } else {
            None
        }
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Failed { error } | Self::Blocked { error } => Some(error),
            Self::Cancelled => Some("cancelled"),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Record {
    #[serde(flatten)]
    pub state: State,
    pub stderr: String,
    pub elapsed_ms: u64,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub success: bool,
    /// Top-level node ID to its publishing step (possibly inside a package).
    pub outputs: BTreeMap<String, String>,
    pub nodes: BTreeMap<String, Record>,
}

/// Observers must return promptly. Stream chunks are provisional bytes.
pub enum Update<'a> {
    Status(&'a str, &'a Record),
    Chunk(&'a str, Stream, &'a [u8]),
}

#[derive(Clone)]
struct Run<'a> {
    plan: &'a Plan,
    records: Vec<Record>,
    running: usize,
    jobs: usize,
}

impl<'a> Run<'a> {
    fn new(plan: &'a Plan, jobs: usize) -> Self {
        Self {
            plan,
            records: vec![Record::default(); plan.len()],
            running: 0,
            jobs: jobs.clamp(1, 32),
        }
    }

    fn available(&self, i: usize) -> bool {
        self.plan.steps[i]
            .dependencies
            .iter()
            .all(|&j| self.records[j].state.output().is_some())
    }

    fn start(&mut self, i: usize) -> bool {
        if self.running == self.jobs
            || !matches!(self.records[i].state, State::Pending)
            || !self.available(i)
        {
            return false;
        }
        self.records[i].state = State::Running;
        self.running += 1;
        true
    }

    fn stdin(&self, i: usize) -> anyhow::Result<Vec<u8>> {
        let step = &self.plan.steps[i];
        let inputs = step
            .inputs
            .iter()
            .map(|(port, &source)| {
                let value = self.records[source]
                    .state
                    .output()
                    .expect("start checked all inputs");
                (port.as_str(), value)
            })
            .collect();
        adapter::stdin(&step.task, inputs)
    }

    fn complete(
        &mut self,
        i: usize,
        result: Outcome,
        elapsed_ms: u64,
        cancelled: bool,
    ) -> Vec<usize> {
        if !matches!(self.records[i].state, State::Running) {
            return Vec::new();
        }
        self.running -= 1;
        let state = if cancelled {
            State::Cancelled
        } else {
            match result.stdout {
                Ok(output) => State::Succeeded { output },
                Err(error) => State::Failed { error },
            }
        };
        self.records[i] = Record {
            state,
            stderr: result.stderr,
            elapsed_ms,
        };
        let mut changed = vec![i];
        if self.records[i].state.error().is_some() {
            changed.extend(self.settle(i + 1, false));
        }
        changed
    }

    // The plan is topological. A single forward pass closes the entire
    // failed subtree, even if another prerequisite is still running.
    // During cancellation only independent ready work is itself cancelled.
    // Other pending steps retain a cause when their prerequisite terminates.
    fn settle(&mut self, first: usize, cancelling: bool) -> Vec<usize> {
        let mut changed = Vec::new();
        for (i, step) in self.plan.steps.iter().enumerate().skip(first) {
            if !matches!(self.records[i].state, State::Pending) {
                continue;
            }
            self.records[i].state = if let Some(&p) = step
                .dependencies
                .iter()
                .find(|&&p| self.records[p].state.error().is_some())
            {
                let error = format!(
                    "{} {}",
                    self.plan.steps[p].id,
                    self.records[p].state.label()
                );
                State::Blocked { error }
            } else if cancelling && self.available(i) {
                State::Cancelled
            } else {
                continue;
            };
            changed.push(i);
        }
        changed
    }
}

impl Plan {
    pub fn run(
        &self,
        jobs: usize,
        cancel: &AtomicBool,
        observe: impl Fn(Update<'_>) + Sync,
    ) -> Report {
        let mut run = Run::new(self, jobs);
        let observe = &observe;
        thread::scope(|scope| {
            let (send, receive) = mpsc::channel();
            loop {
                for (i, step) in self.steps.iter().enumerate() {
                    if cancel.load(Ordering::Relaxed) {
                        for j in run.settle(0, true) {
                            observe(Update::Status(&self.steps[j].id, &run.records[j]));
                        }
                        break;
                    }
                    if !run.start(i) {
                        continue;
                    }
                    observe(Update::Status(&step.id, &run.records[i]));
                    let input = run.stdin(i);
                    let tx = send.clone();
                    let launch = thread::Builder::new().spawn_scoped(scope, move || {
                        let started = Instant::now();
                        // A failed worker must still deliver one terminal transition.
                        let result =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                                || match input {
                                    Ok(data) => adapter::execute(
                                        &step.task,
                                        &data,
                                        cancel,
                                        |stream, bytes| {
                                            observe(Update::Chunk(&step.id, stream, bytes))
                                        },
                                    ),
                                    Err(error) => failure(format!("{error:#}")),
                                },
                            ))
                            .unwrap_or_else(|_| failure("worker panicked".into()));
                        let _ = tx.send((i, result, started.elapsed().as_millis() as u64));
                    });
                    if let Err(error) = launch {
                        send.send((i, failure(format!("cannot start worker: {error}")), 0))
                            .unwrap();
                    }
                }
                if run.running == 0 {
                    break;
                }
                let (i, result, ms) = receive.recv().expect("one outcome per worker");
                for j in run.complete(i, result, ms, cancel.load(Ordering::Relaxed)) {
                    observe(Update::Status(&self.steps[j].id, &run.records[j]));
                }
            }
        });
        Report {
            success: run.records.iter().all(|r| r.state.output().is_some()),
            outputs: self.outputs().map(|(k, v)| (k.into(), v.into())).collect(),
            nodes: self
                .steps
                .iter()
                .map(|s| s.id.clone())
                .zip(run.records)
                .collect(),
        }
    }
}

fn failure(error: String) -> Outcome {
    Outcome {
        stdout: Err(error),
        stderr: String::new(),
    }
}

#[cfg(test)]
mod conformance;
