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
    engine::{Record, State, Update},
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
    handle: JoinHandle<anyhow::Result<Saved>>,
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
    pub revision: u64,
    aliases: BTreeMap<String, String>,
    passive: BTreeSet<String>,
    tails: BTreeMap<String, [Vec<u8>; 2]>,
    pub summary: Option<String>,
}

impl Live {
    pub fn start(path: &Path, graph: &Workflow, jobs: usize) -> anyhow::Result<Self> {
        let mut live = Self::default();
        let plan = graph.validate()?;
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
        preview: &recovery::Preview,
        action: recovery::Action,
        jobs: usize,
    ) -> anyhow::Result<()> {
        let id = preview.run_id.clone();
        let rev = preview.revision;
        let fresh = matches!(action, recovery::Action::Fresh);
        self.launch(move |cancel, observe| {
            recovery::execute(&id, Some(rev), action, jobs, cancel, observe)
        })?;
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
            run(&flag, &|update| match update {
                Update::Run(id) => {
                    let _ = updates.send(Notice::Run(id.into()));
                }
                Update::Status(id, rec) => {
                    let _ = updates.send(Notice::Status(id.into(), rec.clone()));
                }
                Update::Chunk(id, stream, bytes) => {
                    let _ = preview.try_send((id.into(), stream, bytes.to_vec()));
                }
            })
        })?;
        self.job = Some(Job {
            cancel,
            handle,
            status,
            chunks,
        });
        Ok(())
    }

    pub fn load(&mut self, saved: Saved) {
        self.run_id = saved.info.run_id;
        self.revision = saved.info.revision;
        self.passive = saved.plan.passive_steps().map(str::to_owned).collect();
        self.aliases = saved.report.outputs;
        self.records = saved.report.nodes;
        self.rollback = saved.report.rollback;
        self.uncompensated = saved.report.uncompensated;
        self.summary = Some(match saved.info.status {
            Status::Succeeded => format!("Run complete · {} succeeded", self.records.len()),
            Status::Cancelled => "Run cancelled · u recover".into(),
            Status::Failed => {
                let failed = self
                    .records
                    .iter()
                    .find(|(_, r)| matches!(r.state, State::Failed { .. }));
                let count = self
                    .records
                    .values()
                    .filter(|r| matches!(r.state, State::Blocked { .. }))
                    .count();
                format!(
                    "{} failed · {count} blocked · u recover",
                    failed.map_or("Run", |(id, _)| id)
                )
            }
            Status::RolledBack => {
                format!("Rolled back · {} without hooks", self.uncompensated.len())
            }
            Status::RollbackFailed => "Rollback failed · u recover".into(),
            Status::RollbackInterrupted => "Rollback interrupted · u recover".into(),
            Status::Interrupted => "Run interrupted · u recover".into(),
            Status::Running | Status::RollingBack => "Snapshot of active run · u refresh".into(),
        });
    }

    pub fn running(&self) -> bool {
        self.job.is_some()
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
                Ok(Ok(saved)) => self.load(saved),
                result => {
                    // A failed journal write can leave an unknown intent.
                    // Drop provisional records until a durable read succeeds.
                    *self = Self::default();
                    self.summary = Some(match result {
                        Ok(Err(err)) => format!("Run error · {err:#}"),
                        _ => "Runner stopped · u recover".into(),
                    });
                }
            }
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

    pub fn record<'a>(&'a self, id: &'a str) -> Option<&'a Record> {
        let output = self.aliases.get(id)?;
        if output != id {
            // A blocked output can hide a member that needs intervention.
            // Prioritize by outcome, independent of qualified name ordering.
            let mut important = None;
            let mut priority = 0;
            for (_, record) in self.members(id) {
                let rank = match record.state {
                    State::Unknown => 4,
                    State::Failed { .. } => 3,
                    State::Cancelled => 2,
                    State::Running => 1,
                    _ => 0,
                };
                if rank > priority {
                    priority = rank;
                    important = Some(record);
                }
            }
            if important.is_some() {
                return important;
            }
        }
        self.records.get(output)
    }

    pub fn label(&self, id: &str) -> &str {
        let mut undone = false;
        let mut waiting = false;
        for (step, rec) in &self.rollback {
            if step.split('/').next() == Some(id) {
                match rec.state {
                    State::Unknown => return "unknown",
                    State::Failed { .. } => return "undo error",
                    State::Running => return "undoing",
                    State::Cancelled => return "cancelled",
                    State::Blocked { .. } => return "blocked",
                    State::Succeeded { .. } => undone = true,
                    State::Pending => waiting = true,
                    State::Skipped { .. } => (),
                    State::Limited { .. } => return "limited",
                }
            }
        }
        if waiting {
            return "undo wait";
        }
        if undone {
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
        self.record(id).map_or_else(
            || if self.running() { "pending" } else { "ready" },
            |r| r.state.label(),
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
