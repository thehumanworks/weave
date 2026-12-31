//! Advance before offering a slot. A refusal, including a late writer,
//! cannot keep a request queued. Wall-clock corrections never rewind us.
use super::schedule::Schedule;

pub struct Clock {
    schedule: Schedule,
    watermark: i64,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Tick {
    /// First missed occurrence if time passed over one or more matching minutes.
    pub missed: Option<i64>,
    pub offer: Option<i64>,
}

impl Clock {
    pub fn new(schedule: Schedule, now: i64) -> Self {
        Self {
            schedule,
            watermark: now,
        }
    }

    /// Next dates after the last observed minute, including at readiness.
    pub fn next_utc(&self) -> Vec<String> {
        self.schedule.next_utc(self.watermark)
    }

    pub fn observe(&mut self, now: i64) -> Tick {
        if now <= self.watermark {
            return Tick::default();
        }
        let previous = std::mem::replace(&mut self.watermark, now);
        let missed = self.schedule.next_after(previous).filter(|&m| m < now);
        let offer = self.schedule.matches(now).then_some(now);
        Tick { missed, offer }
    }
}

#[test]
fn clock_matches_calendar_oracle_across_stalls_and_backward_jumps() {
    // Match the finite calendar in formal/triggers/Clock.tla.
    let calendar = Schedule::parse("59,0,2,3 * * * *").unwrap();
    let due = [-1, 0, 2, 3];
    for start in -2..=3 {
        for first in -2..=3 {
            for second in -2..=3 {
                let mut clock = Clock::new(calendar.clone(), start);
                let mut high = start;
                for minute in [start, first, first, second, second] {
                    assert_eq!(clock.next_utc(), calendar.next_utc(high));
                    let tick = clock.observe(minute);
                    assert_eq!(
                        tick.offer,
                        (minute > high && due.contains(&minute)).then_some(minute)
                    );
                    assert_eq!(
                        tick.missed,
                        due.iter().copied().find(|&m| m > high && m < minute)
                    );
                    high = high.max(minute);
                }
            }
        }
    }
}
