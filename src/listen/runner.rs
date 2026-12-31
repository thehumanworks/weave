//! Keep cancellation independent of a slow client, journal or output pipe.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use super::Bounds;
use anyhow::Result;
use weave::recovery::{Status, delivery::Pending};

pub(super) fn bounded<T>(
    stop: &AtomicBool,
    limit: Duration,
    work: impl FnOnce(&AtomicBool) -> T,
) -> (T, bool) {
    let start = Instant::now();
    let cancel = AtomicBool::new(stop.load(Ordering::Acquire));
    thread::scope(|scope| {
        let (tx, rx) = mpsc::channel::<()>();
        let cancel = &cancel;
        let watch = scope.spawn(move || {
            loop {
                let interrupted = stop.load(Ordering::Acquire);
                if interrupted || start.elapsed() >= limit {
                    cancel.store(true, Ordering::Release);
                    return !interrupted;
                }
                if rx.recv_timeout(Duration::from_millis(10))
                    != Err(mpsc::RecvTimeoutError::Timeout)
                {
                    return false;
                }
            }
        });
        let outcome = work(cancel);
        drop(tx);
        (outcome, watch.join().expect("trigger timer"))
    })
}

pub(super) struct Worker {
    id: String,
    handle: JoinHandle<(Result<Status>, bool)>,
}

impl Worker {
    pub fn start(run: Pending, bounds: &Bounds, stop: Arc<AtomicBool>) -> Result<Self> {
        let id = run.id().to_owned();
        let jobs = usize::from(bounds.jobs);
        let limit = Duration::from_secs(u64::from(bounds.timeout));
        let handle = thread::Builder::new()
            .name("trigger".into())
            .spawn(move || {
                bounded(&stop, limit, |cancel| {
                    run.execute(jobs, cancel).map(|saved| saved.info.status)
                })
            })?;
        Ok(Self { id, handle })
    }

    pub fn done(&self) -> bool {
        self.handle.is_finished()
    }

    pub fn finish(self) -> (String, Result<Status>, bool) {
        let (result, timed_out) = self
            .handle
            .join()
            .unwrap_or_else(|_| (Err(anyhow::anyhow!("worker stopped")), false));
        (self.id, result, timed_out)
    }
}
