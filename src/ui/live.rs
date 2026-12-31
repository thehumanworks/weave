//! Keep terminal traffic off the worker threads. Only transient previews can
//! be dropped. The final report always contains the complete published value.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

use weave::{
    engine::{Record, State, StepInputs, Update},
    model::Workflow,
    process::Stream,
    recovery::{self, Saved, Status},
};

type Preview = (String, Stream, Vec<u8>);

enum Notice {
    Run(String),
    Status(String, Record),
}

struct Job {
    cancel: Arc<AtomicBool>,
    handle: JoinHandle<anyhow::Result<(Saved, recovery::Inspection)>>,
    status: mpsc::Receiver<Notice>,
    chunks: mpsc::Receiver<Preview>,
}

#[derive(Default)]
pub struct Live {
    job: Option<Job>,
    pub records: BTreeMap<String, Record>,
    pub rollback: BTreeMap<String, Record>,
    pub uncompensated: Vec<String>,
    pub run_id: String,
    /// Show View instead of Run until the operator inspects this completion.
    pub(super) unread: bool,
    pub revision: u64,
    pub event_input: Option<String>,
    inspection: Option<recovery::Inspection>,
    // Derived from one saved plan. Live updates have no durable revision
    // to review yet, so launching a job clears these shortcuts.
    pub causes: BTreeMap<String, Vec<Arc<str>>>,
    pub bindings: BTreeMap<Arc<str>, StepInputs>,
    pub retryable: BTreeSet<String>,
    aliases: BTreeMap<String, String>,
    counted_ends: BTreeSet<String>,
    passive: BTreeSet<String>,
    tails: BTreeMap<String, [Vec<u8>; 2]>,
    summary: Option<Result<Status, String>>,
}

// The compiler reserves /@N for a single iteration, either on a card,
// inside its package, or before a package member (box/@2/task).
fn round(step: &str) -> u32 {
    step.split_once("/@")
        .and_then(|(_, suffix)| suffix.split('/').next()?.parse().ok())
        .unwrap_or(0)
}

fn same_output(step: &str, output: &str) -> bool {
    fn path(id: &str) -> impl Iterator<Item = &str> {
        id.split('/').filter(|part| !part.starts_with('@'))
    }
    path(step).eq(path(output))
}

impl Live {
    fn track_loops(&mut self, graph: &Workflow) {
        self.counted_ends = graph
            .loops
            .iter()
            .map(|region| region.end.clone())
            .collect();
    }

    pub fn start(path: &Path, graph: &Workflow, jobs: usize) -> anyhow::Result<Self> {
        let mut live = Self::default();
        let plan = graph.validate()?;
        live.track_loops(graph);
        live.passive.extend(plan.passive_steps().map(str::to_owned));
        live.aliases
            .extend(plan.outputs().map(|(k, v)| (k.to_owned(), v.to_owned())));
        let path = path.to_owned();
        let graph = graph.clone();
        live.launch(move |cancel, observe| recovery::start(&path, &graph, jobs, cancel, observe))?;
        Ok(live)
    }

    pub fn recover(
        &mut self,
        reviewed: recovery::ReviewedAction,
        jobs: usize,
    ) -> anyhow::Result<()> {
        let fresh = matches!(reviewed.action(), recovery::Action::Fresh);
        self.launch(move |cancel, observe| reviewed.execute(jobs, cancel, observe))?;
        if fresh {
            self.records.clear();
            self.rollback.clear();
            self.uncompensated.clear();
            self.run_id.clear();
        }
        self.summary = None;
        Ok(())
    }

    fn launch(
        &mut self,
        run: impl FnOnce(&AtomicBool, &(dyn Fn(Update<'_>) + Sync)) -> anyhow::Result<Saved>
        + Send
        + 'static,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(!self.running(), "Stop the run first");
        let (updates, status) = mpsc::channel();
        let (preview, chunks) = mpsc::sync_channel(32);
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let handle = thread::Builder::new().spawn(move || {
            let saved = run(&flag, &|update| match update {
                Update::Run(id) => {
                    let _ = updates.send(Notice::Run(id.into()));
                }
                Update::Status(id, rec) => {
                    let _ = updates.send(Notice::Status(id.into(), rec.clone()));
                }
                Update::Chunk(id, stream, bytes) => {
                    let _ = preview.try_send((id.into(), stream, bytes.to_vec()));
                }
            })?;
            // Keep the final evidence pass off the redraw thread.
            let inspection = saved.inspection()?;
            Ok((saved, inspection))
        })?;
        self.job = Some(Job {
            cancel,
            handle,
            status,
            chunks,
        });
        self.causes.clear();
        self.bindings.clear();
        self.retryable.clear();
        self.inspection = None;
        Ok(())
    }

    pub fn load(&mut self, saved: Saved) -> anyhow::Result<()> {
        let inspection = saved.inspection()?;
        self.display(saved, inspection);
        self.unread = false;
        Ok(())
    }

    fn display(&mut self, saved: Saved, inspection: recovery::Inspection) {
        self.inspection = Some(inspection);
        self.causes = saved.failed_inputs();
        self.bindings = saved.step_inputs().map(|v| (v.step.clone(), v)).collect();
        self.retryable = saved.retryable_steps().map(str::to_owned).collect();
        self.track_loops(&saved.workflow);
        self.run_id = saved.info.run_id;
        self.event_input = saved.info.trigger.and_then(|origin| origin.input);
        self.revision = saved.info.revision;
        self.passive = saved.plan.passive_steps().map(str::to_owned).collect();
        self.aliases = saved.report.outputs;
        self.records = saved.report.nodes;
        self.rollback = saved.report.rollback;
        self.uncompensated = saved.report.uncompensated;
        self.summary = Some(Ok(saved.info.status));
    }

    pub fn inspection(&self) -> anyhow::Result<&recovery::Inspection> {
        self.inspection
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Inspect a saved run first"))
    }

    pub fn summary(&self, cols: u16) -> Option<String> {
        let status = match self.summary.as_ref()? {
            Ok(status) => status,
            Err(error) => return Some(error.clone()),
        };
        Some(match status {
            Status::Succeeded => {
                let skipped = self
                    .records
                    .values()
                    .filter(|r| matches!(r.state, State::Skipped { .. }))
                    .count();
                let succeeded = self.records.len() - skipped;
                if cols < 40 && skipped > 0 {
                    format!("{succeeded} OK · {skipped} skipped")
                } else if cols < 30 {
                    format!("Run complete · {succeeded} OK")
                } else if skipped == 0 {
                    format!("Run complete · {succeeded} succeeded")
                } else {
                    format!("Run complete · {succeeded} succeeded · {skipped} skipped")
                }
            }
            Status::Cancelled => "Run cancelled · u recover".into(),
            Status::Failed => {
                let failed = self
                    .records
                    .iter()
                    .find(|(_, r)| matches!(r.state, State::Failed { .. } | State::Limited { .. }));
                let count = self
                    .records
                    .values()
                    .filter(|r| matches!(r.state, State::Blocked { .. }))
                    .count();
                let (id, state) = failed.map_or(("Run", "failed"), |(id, rec)| {
                    (id.as_str(), rec.state.label())
                });
                let problem = format!("{id} {state}");
                let detail = format!("{problem} · {count} blocked");
                [format!("{detail} · u recover"), detail, problem]
                    .into_iter()
                    .find(|line| line.chars().count() < usize::from(cols))
                    .unwrap_or_else(|| format!("Run {state}"))
            }
            Status::RolledBack => {
                format!("Rolled back · {} without hooks", self.uncompensated.len())
            }
            Status::RollbackFailed => "Rollback failed · u recover".into(),
            Status::RollbackInterrupted => "Rollback interrupted · u recover".into(),
            Status::Interrupted => "Run interrupted · u recover".into(),
            Status::Running | Status::RollingBack => "Snapshot of active run · u refresh".into(),
        })
    }

    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    // Mouse and keyboard use the same transition even if a tiny workflow
    // starts and finishes between two key presses.
    pub(super) fn show_result(&self) -> bool {
        self.running() || self.unread
    }

    pub fn stop(&self) {
        if let Some(job) = &self.job {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn poll(&mut self) -> bool {
        let Some(job) = &self.job else {
            return false;
        };
        if job.handle.is_finished() {
            let job = self.job.take().unwrap();
            self.tails.clear();
            match job.handle.join() {
                Ok(Ok((saved, inspection))) => self.display(saved, inspection),
                result => {
                    // A failed journal write can leave an unknown intent.
                    // Drop provisional records until a durable read succeeds.
                    *self = Self::default();
                    self.summary = Some(Err(match result {
                        Ok(Err(err)) if err.is::<recovery::StaleRevision>() => {
                            super::runs::REFRESH.into()
                        }
                        Ok(Err(err)) => format!("Run error · {err:#}"),
                        _ => "Runner stopped · u recover".into(),
                    }));
                }
            }
            self.unread = true;
            return true;
        }
        let mut changed = false;
        for item in job.status.try_iter() {
            match item {
                Notice::Run(id) => self.run_id = id,
                Notice::Status(id, rec) => {
                    if let Some(step) = id.strip_prefix("rollback:") {
                        self.rollback.insert(step.to_owned(), rec);
                    } else {
                        self.records.insert(id, rec);
                    }
                }
            }
            changed = true;
        }
        for (id, stream, data) in job.chunks.try_iter().take(32) {
            let bytes =
                &mut self.tails.entry(id).or_default()[usize::from(stream == Stream::Stderr)];
            bytes.extend(data);
            bytes.drain(..bytes.len().saturating_sub(8192));
            changed = true;
        }
        changed
    }

    pub fn members<'a>(&'a self, id: &'a str) -> impl Iterator<Item = (&'a str, &'a Record)> {
        self.records.iter().filter_map(move |(key, rec)| {
            (key.split('/').next() == Some(id)).then_some((key.as_str(), rec))
        })
    }

    // Conditional loops can exit early. A counted End only publishes its
    // exact final output, even when the final pass is skipped or blocked.
    // Always surface a member needing intervention first.
    fn primary<'a>(&'a self, id: &'a str, undo: bool) -> Option<(&'a str, &'a Record)> {
        let output = self.aliases.get(id).map_or(id, String::as_str);
        let counted_end = !undo && self.counted_ends.contains(id);
        if !undo && let Some(rec) = self.records.get(id) {
            return Some((id, rec));
        }
        let records = if undo { &self.rollback } else { &self.records };
        records
            .iter()
            .filter(|(step, _)| step.split('/').next() == Some(id))
            .filter_map(|(step, rec)| {
                let rank = match rec.state {
                    State::Unknown => 7,
                    State::Failed { .. } | State::Limited { .. } => 6,
                    State::Cancelled => 5,
                    State::Running => 4,
                    _ if counted_end && step == output => 3,
                    _ if !undo && !same_output(step, output) => return None,
                    State::Succeeded { .. } if !undo => 3,
                    State::Blocked { .. } => 2,
                    State::Pending if undo => 1,
                    State::Skipped { .. } if undo => return None,
                    State::Skipped { .. } => 1,
                    State::Pending | State::Succeeded { .. } => 0,
                };
                // A chain of inactive rounds points back to its first cause.
                let n = round(step);
                let order = if !undo && rank < 3 { u32::MAX - n } else { n };
                Some(((rank, order), (step.as_str(), rec)))
            })
            .max_by_key(|(priority, _)| *priority)
            .map(|(_, step)| step)
    }

    pub fn focus<'a>(&'a self, id: &'a str) -> Option<&'a str> {
        self.primary(id, true)
            .or_else(|| self.primary(id, false))
            .map(|(step, _)| step)
    }

    pub fn output<'a>(&'a self, id: &'a str) -> Option<&'a str> {
        self.primary(id, false)?.1.state.output()
    }

    pub fn iteration(&self, id: &str) -> Option<u32> {
        self.focus(id).map(round).filter(|&n| n > 0)
    }

    // Keep current output and live logs in reach even when an earlier round
    // printed megabytes. Show the remaining history in numeric round order.
    pub fn details<'a>(&'a self, id: &'a str) -> Vec<(&'a str, &'a Record)> {
        let focus = self.focus(id);
        let mut steps: Vec<_> = self.members(id).collect();
        steps.sort_by_key(|(step, _)| (Some(*step) != focus, round(step)));
        steps
    }

    pub fn label(&self, id: &str) -> &'static str {
        if let Some((_, rec)) = self.primary(id, true) {
            match rec.state {
                State::Unknown => return "unknown",
                State::Failed { .. } | State::Limited { .. } => return "undo error",
                State::Running => return "undoing",
                State::Cancelled => return "cancelled",
                State::Blocked { .. } => return "blocked",
                State::Pending => return "undo wait",
                State::Succeeded { .. } | State::Skipped { .. } => (),
            }
            // A package may contain several distinct effects. One completed
            // undo does not settle an interrupted or partly covered package.
            if self.members(id).any(|(step, forward)| {
                forward.state.value().is_some()
                    && !self.passive.contains(step)
                    && self
                        .rollback
                        .get(step)
                        .is_none_or(|r| r.state.value().is_none())
            }) {
                return "partial";
            }
            return "undo done";
        }
        if self
            .uncompensated
            .iter()
            .any(|step| step.split('/').next() == Some(id))
        {
            return "no hook";
        }
        self.primary(id, false).map_or_else(
            || if self.running() { "pending" } else { "ready" },
            |(_, r)| r.state.label(),
        )
    }

    pub fn preview(&self, id: &str, stream: Stream) -> String {
        self.tails
            .get(id)
            .map(|pair| {
                String::from_utf8_lossy(&pair[usize::from(stream == Stream::Stderr)]).into_owned()
            })
            .unwrap_or_default()
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.stop();
        if let Some(job) = self.job.take() {
            let _ = job.handle.join();
        }
    }
}

#[test]
fn package_surfaces_the_member_needing_intervention() {
    let mut live = Live::default();
    live.aliases.insert("pkg".into(), "pkg/end".into());
    for (name, state) in [
        ("pkg/a_slow", State::Running),
        (
            "pkg/z_failure",
            State::Failed {
                error: "failure".into(),
            },
        ),
        (
            "pkg/end",
            State::Blocked {
                error: "z_failure failed".into(),
            },
        ),
    ] {
        live.records.insert(
            name.into(),
            Record {
                state,
                ..Record::default()
            },
        );
    }
    assert_eq!(live.label("pkg"), "failed");
    live.records.get_mut("pkg/a_slow").unwrap().state = State::Failed { error: "a".into() };
    live.records.get_mut("pkg/z_failure").unwrap().state = State::Unknown;
    assert_eq!(live.label("pkg"), "unknown");
    live.records.get_mut("pkg/a_slow").unwrap().state = State::Succeeded {
        output: "ok".into(),
    };
    live.records.get_mut("pkg/z_failure").unwrap().state = State::Cancelled;
    assert_eq!(live.label("pkg"), "cancelled");
}

#[test]
fn interrupted_package_undo_stays_partial_until_every_success_is_covered() {
    let mut live = Live::default();
    let done = Record {
        state: State::Succeeded { output: "".into() },
        ..Record::default()
    };
    live.records.insert("box/a".into(), done.clone());
    live.records.insert("box/b".into(), done.clone());
    live.rollback.insert("box/b".into(), done.clone());
    assert_eq!(live.label("box"), "partial");
    live.rollback.insert("box/a".into(), Record::default());
    assert_eq!(live.label("box"), "undo wait");
    live.rollback.get_mut("box/b").unwrap().state = State::Unknown;
    assert_eq!(live.label("box"), "unknown");
    live.rollback.insert("box/b".into(), done.clone());
    live.rollback.insert("box/a".into(), done.clone());
    assert_eq!(live.label("box"), "undo done");
    live.records.insert("box/prompt".into(), done);
    live.passive.insert("box/prompt".into());
    assert_eq!(live.label("box"), "undo done");
}

#[test]
fn loop_inspector_keeps_the_active_round_then_lists_numeric_history() {
    let mut live = Live::default();
    live.aliases.insert("gen".into(), "gen/@12".into());
    for i in 1..=12 {
        let state = match i {
            1..=9 => State::Succeeded {
                output: i.to_string().into(),
            },
            10 => State::Running,
            11 => State::Pending,
            _ => State::Skipped {
                reason: "inactive".into(),
            },
        };
        live.records.insert(
            format!("gen/@{i}"),
            Record {
                state,
                ..Record::default()
            },
        );
    }
    assert_eq!(live.label("gen"), "running");
    assert_eq!(live.iteration("gen"), Some(10));
    let details: Vec<_> = live
        .details("gen")
        .into_iter()
        .map(|(id, _)| round(id))
        .collect();
    assert_eq!(details, [10, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 12]);
    live.records.get_mut("gen/@10").unwrap().state = State::Succeeded {
        output: "done".into(),
    };
    live.records.get_mut("gen/@11").unwrap().state = State::Skipped {
        reason: "exit".into(),
    };
    assert_eq!(live.label("gen"), "succeeded");
    assert_eq!(live.details("gen")[0].1.state.output(), Some("done"));
    live.summary = Some(Ok(Status::Succeeded));
    assert_eq!(live.summary(22).unwrap(), "10 OK · 2 skipped");
    assert_eq!(
        live.summary(124).unwrap(),
        "Run complete · 10 succeeded · 2 skipped"
    );
    live.records.get_mut("gen/@10").unwrap().state = State::Limited {
        error: "max_steps".into(),
    };
    live.summary = Some(Ok(Status::Failed));
    assert_eq!(live.label("gen"), "limited");
    assert!(live.summary(22).unwrap().starts_with("gen/@10 limited"));

    for record in live.records.values_mut() {
        record.state = State::Blocked {
            error: "earlier round unavailable".into(),
        };
    }
    assert_eq!(live.focus("gen"), Some("gen/@1"));
}

#[test]
fn counted_end_shows_the_final_pass_even_if_only_an_earlier_pass_produced_output() {
    let mut live = Live::default();
    live.counted_ends.insert("box".into());
    live.aliases.insert("box".into(), "box/@2/end".into());
    live.records.insert(
        "box/@1/end".into(),
        Record {
            state: State::Succeeded {
                output: "old".into(),
            },
            ..Record::default()
        },
    );
    for state in [
        State::Skipped {
            reason: "inactive".into(),
        },
        State::Blocked {
            error: "prior failure".into(),
        },
    ] {
        let label = state.label();
        live.records.insert(
            "box/@2/end".into(),
            Record {
                state,
                ..Record::default()
            },
        );
        assert_eq!(live.label("box"), label);
        let details = live.details("box");
        assert_eq!(details[0].0, "box/@2/end");
        assert_eq!(details[1].1.state.output(), Some("old"));
    }
    live.records.insert(
        "box/@2/work".into(),
        Record {
            state: State::Unknown,
            ..Record::default()
        },
    );
    assert_eq!(live.label("box"), "unknown");
}

#[test]
fn repeated_package_preserves_the_output_identity_and_surfaces_limited_members() {
    let mut live = Live::default();
    live.aliases.insert("box".into(), "box/@3/end".into());
    for (step, state) in [
        (
            "box/@1/end",
            State::Succeeded {
                output: "result".into(),
            },
        ),
        (
            "box/@2/work",
            State::Succeeded {
                output: "intermediate".into(),
            },
        ),
        (
            "box/@3/end",
            State::Skipped {
                reason: "inactive".into(),
            },
        ),
        ("box_extra/@1", State::Unknown),
    ] {
        live.records.insert(
            step.into(),
            Record {
                state,
                ..Record::default()
            },
        );
    }
    assert_eq!(live.focus("box"), Some("box/@1/end"));
    live.records.get_mut("box/@2/work").unwrap().state = State::Limited {
        error: "max_steps".into(),
    };
    assert_eq!(live.label("box"), "limited");
    assert_eq!(live.focus("box"), Some("box/@2/work"));
}

#[test]
fn loop_inside_a_package_surfaces_the_specific_hook_that_needs_attention() {
    let mut live = Live::default();
    for i in 1..=10 {
        let step = format!("box/gen/@{i}");
        let rec = Record {
            state: State::Succeeded {
                output: "done".into(),
            },
            ..Record::default()
        };
        live.records.insert(step.clone(), rec.clone());
        live.rollback.insert(
            step,
            Record {
                state: match i {
                    1 => State::Pending,
                    2 => State::Unknown,
                    _ => rec.state,
                },
                ..Record::default()
            },
        );
    }
    assert_eq!(live.label("box"), "unknown");
    assert_eq!(live.details("box")[0].0, "box/gen/@2");
    live.rollback.get_mut("box/gen/@2").unwrap().state = State::Running;
    assert_eq!(live.label("box"), "undoing");
    assert_eq!(live.iteration("box"), Some(2));
}
