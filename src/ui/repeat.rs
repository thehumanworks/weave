//! Terminal input has no portable key-up event or gesture identity. Keep
//! one gesture across a change of document or dimensions, without a timer.
use super::{Event, Key, Mouse, Point};

#[derive(Clone, Copy, Default)]
pub(super) enum LastInput {
    #[default]
    None,
    Press {
        down: Point,
        up: Point,
        blocked: Option<&'static str>,
    },
    Switch(Key),
}

impl LastInput {
    pub(super) fn resized(&mut self) {
        self.retire("Resized · tap nearby");
    }

    pub(super) fn retire(&mut self, hint: &'static str) {
        if let Self::Press { blocked, .. } = self {
            *blocked = Some(hint);
        }
    }

    // Only a release on the original button can finish a press. Keep
    // both endpoints if the finger moved within that button.
    pub(super) fn released(&mut self, point: Point) {
        if let Self::Press { up, .. } = self {
            *up = point;
        }
    }

    pub(super) fn blocked(&mut self, event: &Event) -> Option<&'static str> {
        match *event {
            Event::Mouse(Mouse::Down, x, y) => {
                let at = (x.into(), y.into());
                if let Self::Press {
                    down,
                    up,
                    blocked: Some(hint),
                } = *self
                    && (at == down || at == up)
                {
                    return Some(hint);
                }
                *self = Self::Press {
                    down: at,
                    up: at,
                    blocked: None,
                };
            }
            Event::Mouse(..) => (),
            Event::Key(key) if matches!(*self, Self::Switch(previous) if previous == key) => {
                return Some("Repeated key ignored");
            }
            Event::Key(_) | Event::Paste(_) | Event::PasteTooLarge => *self = Self::None,
        }
        None
    }
}
