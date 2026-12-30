//! The camera and pointer live in projected terminal cells. Only edits to the
//! document cross back into the workflow's unscaled coordinate system.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Zoom {
    Map,
    Compact,
    #[default]
    Normal,
    Large,
    Detail,
}

impl Zoom {
    pub fn percent(self) -> i32 {
        match self {
            Self::Map => 35,
            Self::Compact => 65,
            Self::Normal => 100,
            Self::Large => 140,
            Self::Detail => 200,
        }
    }

    fn step(self, delta: i32) -> Self {
        use Zoom::*;
        match (self, delta.signum()) {
            (_, 0) => Normal,
            (Map | Compact, -1) => Map,
            (Map, _) | (Normal, -1) => Compact,
            (Compact, _) | (Large, -1) => Normal,
            (Normal, _) | (Detail, -1) => Large,
            _ => Detail,
        }
    }

    pub fn overview(self) -> bool {
        self.percent() < 100
    }

    pub fn scale(self, value: i32) -> i32 {
        (value * self.percent() + 50).div_euclid(100)
    }

    pub fn project(self, p: Position) -> Position {
        Position {
            x: self.scale(p.x),
            y: self.scale(p.y),
        }
    }

    pub fn unproject(self, x: i32, y: i32) -> Position {
        let inverse = |v: i32| (v * 100 + self.percent() / 2).div_euclid(self.percent());
        pos(inverse(x), inverse(y))
    }

    pub fn width(self, view: View) -> u16 {
        (self.scale(CARD_WIDTH.into()) as u16).min(view.w.max(CARD_WIDTH))
    }

    pub fn height(self, h: u16) -> u16 {
        self.scale(h.into()).max(2) as u16
    }
}

// Allow room to center a card at either world limit, including at 200%.
pub(super) fn camera(x: i32, y: i32) -> Position {
    const LIMIT: i32 = WORLD_LIMIT * 2 + u16::MAX as i32;
    Position {
        x: x.clamp(-LIMIT, LIMIT),
        y: y.clamp(-LIMIT, LIMIT),
    }
}

impl Editor {
    pub(super) fn mobile_by(&mut self, delta: i32, view: View) {
        if let Some(index) = self.mobile_shift(delta) {
            self.pick(index, view);
        }
    }

    pub(super) fn set_zoom(&mut self, delta: i32, view: View) {
        self.escape();
        self.phone = false;
        self.zoom = self.zoom.step(delta);
        self.focus(view);
    }

    pub(super) fn focus(&mut self, view: View) {
        let Ok(node) = self.selected() else { return };
        let p = self.zoom.project(node.position.unwrap());
        let h = self.zoom.height(card_height(self.graph(), node));
        self.camera = camera(
            p.x - (i32::from(view.w) - i32::from(self.zoom.width(view))) / 2,
            p.y - i32::from(view.h.saturating_sub(h)) / 2,
        );
    }

    // Recenter on resize without throwing away a user-selected zoom level.
    pub(super) fn fit(&mut self, view: View) {
        let Some((left, top, w, h)) = self.bounds(view) else {
            self.camera = camera(-2, -1);
            return;
        };
        if w <= i32::from(view.w) && h <= i32::from(view.h) {
            self.camera = camera(
                left - (i32::from(view.w) - w) / 2,
                top - (i32::from(view.h) - h) / 2,
            );
        } else {
            self.focus(view);
        }
    }

    pub(super) fn frame_graph(&mut self, view: View) {
        self.escape();
        self.phone = false;
        // Include return wires that run outside the cards. Leave the regular
        // resize path cheap and preserve its zoom and selected node.
        for zoom in [Zoom::Normal, Zoom::Compact, Zoom::Map] {
            self.zoom = zoom;
            let Some((mut left, mut top, w, h)) = self.bounds(view) else {
                self.fit(view);
                return;
            };
            let mut right = left + w;
            let mut bottom = top + h;
            if w > i32::from(view.w) || h > i32::from(view.h) {
                continue;
            }
            let (scene, _) = self.scene(view);
            for &(x, y) in scene.wires.iter().flat_map(|wire| &wire.points) {
                let x = x + self.camera.x;
                let y = y + self.camera.y;
                left = left.min(x);
                top = top.min(y);
                right = right.max(x + 1);
                bottom = bottom.max(y + 1);
            }
            if right - left <= i32::from(view.w) && bottom - top <= i32::from(view.h) {
                self.camera = camera(
                    left - (i32::from(view.w) - right + left) / 2,
                    top - (i32::from(view.h) - bottom + top) / 2,
                );
                return;
            }
        }
        self.fit(view);
        self.notice("Graph exceeds view · pan or tap Flow");
    }

    fn bounds(&self, view: View) -> Option<(i32, i32, i32, i32)> {
        let mut left = i32::MAX;
        let mut top = i32::MAX;
        let mut right = i32::MIN;
        let mut bottom = i32::MIN;
        for node in &self.graph().nodes {
            let p = self.zoom.project(node.position.unwrap());
            left = left.min(p.x);
            top = top.min(p.y);
            right = right.max(p.x + i32::from(self.zoom.width(view)));
            bottom = bottom.max(p.y + i32::from(self.zoom.height(card_height(self.graph(), node))));
        }
        if left > right {
            return None;
        }
        Some((left, top, right - left, bottom - top))
    }

    pub(super) fn reveal(&mut self, view: View, p: Position, h: u16) {
        let p = self.zoom.project(p);
        let w = self.zoom.width(view);
        let h = self.zoom.height(h);
        let x = p.x - self.camera.x;
        let y = p.y - self.camera.y;
        if x < 0
            || y < 0
            || x + i32::from(w) > i32::from(view.w)
            || y + i32::from(h) > i32::from(view.h)
        {
            self.camera = camera(
                p.x - (i32::from(view.w) - i32::from(w)) / 2,
                p.y - i32::from(view.h.saturating_sub(h)) / 2,
            );
        }
    }
}
