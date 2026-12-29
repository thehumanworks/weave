//! Keep terminal traffic off the worker threads. Only transient previews can
//! be dropped. The final report always contains the complete published value.
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

use weave::{
    engine::{Record, Report, State, Update},
    plan::Plan,
    process::Stream,
};

type Preview = (String, Stream, Vec<u8>);

struct Job {
    cancel: Arc<AtomicBool>,
    handle: JoinHandle<Report>,
    status: mpsc::Receiver<(String, Record)>,
    chunks: mpsc::Receiver<Preview>,
}

#[derive(Default)]
pub struct Live {
    job: Option<Job>,
    records: BTreeMap<String, Record>,
    aliases: BTreeMap<String, String>,
    tails: BTreeMap<String, [Vec<u8>; 2]>,
    pub summary: Option<String>,
}

impl Live {
    pub fn start(plan: Plan, jobs: usize) -> std::io::Result<Self> {
        let aliases = plan
            .outputs()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        let (updates, status) = mpsc::channel();
        let (preview, chunks) = mpsc::sync_channel(32);
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let handle = thread::Builder::new().spawn(move || {
            plan.run(jobs, &flag, |update| match update {
                Update::Status(id, rec) => {
                    let _ = updates.send((id.into(), rec.clone()));
                }
                Update::Chunk(id, stream, bytes) => {
                    let _ = preview.try_send((id.into(), stream, bytes.to_vec()));
                }
            })
        })?;
        Ok(Self {
            job: Some(Job {
                cancel,
                handle,
                status,
                chunks,
            }),
            aliases,
            records: BTreeMap::new(),
            tails: BTreeMap::new(),
            summary: None,
        })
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
            self.summary = Some(match job.handle.join() {
                Ok(report) => {
                    self.records = report.nodes;
                    if report.success {
                        format!("Run complete · {} succeeded", self.records.len())
                    } else if job.cancel.load(Ordering::Relaxed) {
                        "Run cancelled".into()
                    } else {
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
                            "{} failed · {count} blocked",
                            failed.map_or("Run", |(id, _)| id)
                        )
                    }
                }
                Err(_) => "Runner stopped unexpectedly".into(),
            });
            return true;
        }
        let mut changed = false;
        for (id, record) in job.status.try_iter() {
            self.records.insert(id, record);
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
            let mut running = None;
            for (_, record) in self.members(id) {
                match record.state {
                    State::Failed { .. } => return Some(record),
                    State::Running => running = Some(record),
                    _ => (),
                }
            }
            if running.is_some() {
                return running;
            }
        }
        self.records.get(output)
    }

    pub fn label(&self, id: &str) -> &str {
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
fn a_failed_package_outranks_a_slow_member() {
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
}
