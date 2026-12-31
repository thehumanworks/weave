//! Session-local counts, with no per-request data and no authority over
//! delivery. Only authenticated webhook admission decisions reach here.
use super::{Outcome, Output, Refused};
use serde::Serialize;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub(super) struct Counts {
    duplicate: u64,
    conflict: u64,
    busy: u64,
    receipt_limit: u64,
}

#[derive(Default)]
pub(super) struct Feedback {
    pub counts: Counts,
    shown: Counts,
    last: Option<Instant>,
}

impl Feedback {
    pub fn record(&mut self, outcome: &Outcome) {
        let Outcome::Declined(why) = outcome else {
            return;
        };
        let counter = match why {
            Refused::Existing(_) => &mut self.counts.duplicate,
            Refused::Conflict => &mut self.counts.conflict,
            Refused::Busy => &mut self.counts.busy,
            Refused::Full => &mut self.counts.receipt_limit,
            Refused::Missed => return,
        };
        *counter = counter.saturating_add(1);
    }

    pub fn changes(&self) -> String {
        let counts = self.counts;
        let shown = self.shown;
        [
            ("200 duplicate", counts.duplicate, shown.duplicate),
            ("409 key conflict", counts.conflict, shown.conflict),
            ("429 busy", counts.busy, shown.busy),
            (
                "503 receipts full",
                counts.receipt_limit,
                shown.receipt_limit,
            ),
        ]
        .into_iter()
        .filter(|(_, total, prior)| total != prior)
        .map(|(label, n, _)| format!("{label} ×{n}"))
        .collect::<Vec<_>>()
        .join("\n")
    }

    pub fn notify(&mut self, out: &mut Output) -> std::io::Result<()> {
        if self.shown != self.counts
            && self
                .last
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
        {
            self.last = Some(Instant::now());
            if out.notice(self.changes().into_bytes())? {
                self.shown = self.counts;
            }
        }
        Ok(())
    }
}
