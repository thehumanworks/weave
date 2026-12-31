//! Geometry in integer terminal cells. The canvas and both kinds of
//! pointer interaction share the same card order, ports and coordinates.
use super::view::{ACCENT, FEEDBACK, MUTED};
use super::*;
use std::collections::BTreeMap;
use weave::model::Primitive;
use weave::pixels::{Card, Scene, Wire};

#[derive(Clone, Copy)]
pub(super) struct View {
    pub cols: u16,
    pub rows: u16,
    pub y: i32,
    pub w: u16,
    pub h: u16,
}

impl View {
    pub fn new(size: Size) -> Self {
        let Size { cols, rows, .. } = size;
        let y = if rows >= 22 { 2 } else { 1 };
        Self {
            cols,
            rows,
            w: cols,
            y,
            h: rows.saturating_sub(y as u16 + 3),
        }
        .sidebar(true)
    }

    pub fn sidebar(mut self, visible: bool) -> Self {
        self.w = if visible && self.cols >= 112 {
            self.cols - 32
        } else {
            self.cols
        };
        self
    }

    pub fn portrait(self) -> bool {
        self.cols <= 56 && u32::from(self.rows) * 3 >= u32::from(self.cols) * 2
    }

    pub fn usable(self) -> bool {
        self.cols >= CARD_WIDTH && self.rows >= 9
    }

    pub fn on_canvas(self, (x, y): Point) -> bool {
        (0..i32::from(self.w)).contains(&x) && (self.y..self.y + i32::from(self.h)).contains(&y)
    }

    pub fn field_width(self) -> u16 {
        self.cols.saturating_sub(4).max(1)
    }
    pub fn page(self) -> usize {
        (usize::from(self.rows.saturating_sub(5)) / 2).max(1)
    }
    pub fn bar(self) -> i32 {
        i32::from(self.rows) - 2
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hit {
    Card(usize),
    Input(usize, usize),
    Output(usize, usize),
}

impl Hit {
    pub fn index(self) -> usize {
        match self {
            Self::Card(i) | Self::Input(i, _) | Self::Output(i, _) => i,
        }
    }
}

// Port slots live only during a gesture or menu. The saved binding always
// uses the full name, never this slot or the abbreviated display label.
pub(super) struct Socket<'a> {
    pub hit: Hit,
    pub name: &'a str,
    pub point: Point,
    pub label_x: i32,
    pub width: u16,
}

impl Socket<'_> {
    fn contains(&self, (x, y): Point) -> bool {
        let distance = y.abs_diff(self.point.1);
        // Expand vertically only in the side gutter. The title and the
        // command preview remain safe handles for moving a card.
        distance <= 1 && x.abs_diff(self.point.0) < 2
            || distance == 0 && (self.label_x..self.label_x + i32::from(self.width)).contains(&x)
    }
}

pub(super) fn expandable(task: &Task) -> bool {
    matches!(task, Task::Primitive(p) if p.is_process() || matches!(p, Primitive::Join { .. }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WireId {
    Edge(usize),
    Feedback(usize),
}

impl WireId {
    pub fn label(self, graph: &Workflow) -> String {
        match self {
            Self::Edge(i) => {
                let e = &graph.edges[i];
                format!("{} → {}", e.from, e.to)
            }
            Self::Feedback(i) => {
                let r = &graph.loops[i];
                format!("{}.out → {}", r.end, r.feedback.as_deref().unwrap())
            }
        }
    }
}

impl Editor {
    // The same order as the routed paths, including counted feedback.
    pub fn wire_ids(&self) -> impl Iterator<Item = WireId> + '_ {
        (0..self.graph().edges.len()).map(WireId::Edge).chain(
            self.graph()
                .loops
                .iter()
                .enumerate()
                .filter_map(|(i, r)| r.feedback.as_ref().map(|_| WireId::Feedback(i))),
        )
    }

    pub fn wire_at(&self, view: View, (x, y): Point) -> Option<WireId> {
        let y = y - view.y;
        let scene = self.scene(view).0;
        let mut hits = self.wire_ids().zip(&scene.wires).filter_map(|(id, wire)| {
            wire.points
                .windows(2)
                .any(|pair| {
                    let (a, b) = pair[0].min(pair[1]);
                    let (c, d) = pair[0].max(pair[1]);
                    (a..=c).contains(&x) && (b..=d).contains(&y)
                })
                .then_some(id)
        });
        // Repeated taps on a shared trunk cycle through its branches.
        let first = hits.next()?;
        if self.selected_wire == Some(first) || hits.any(|id| Some(id) == self.selected_wire) {
            return hits.next().or(Some(first));
        }
        Some(first)
    }

    pub fn input_wire(&self, hit: Hit) -> Option<WireId> {
        let to = self.port_label(hit);
        self.wire_ids().find(|id| match *id {
            WireId::Edge(i) => self.graph().edges[i].to == to,
            WireId::Feedback(i) => self.graph().loops[i].feedback.as_ref() == Some(&to),
        })
    }

    // Both renderers, edge routing and hit tests use these card-relative cells.
    pub fn sockets<'a>(&'a self, view: View, node: &'a Node, i: usize) -> Vec<Socket<'a>> {
        let outputs = self.graph().output_names(&node.task);
        let inputs = self.graph().inputs(&node.task).unwrap();
        let mut ports = Vec::with_capacity(outputs.len() + inputs.len().max(1));
        let w = self.zoom.width(view);
        let base_height = card_height(self.graph(), node);
        let h = self.zoom.height(base_height);
        // Leave a row for live status on enlarged cards. Keep ports close
        // to the title and use the extra height for the prompt preview.
        let port_row = |row: i32| match self.zoom {
            Zoom::Large | Zoom::Detail => 3 + self.zoom.scale(row - 2),
            Zoom::Map => (row * i32::from(h) / i32::from(base_height)).min(i32::from(h) - 1),
            _ => self.zoom.scale(row),
        };
        let single = outputs.len() == 1;
        let named = outputs.as_slice() != ["out"];
        for (slot, name) in outputs.into_iter().enumerate() {
            let row = if single {
                port_row(i32::from(base_height) / 2)
            } else {
                port_row(2 + slot as i32 * 2)
            };
            let width = (name.len() as u16).min(w / 2);
            ports.push(Socket {
                hit: Hit::Output(i, slot),
                name,
                point: (i32::from(w) - 1, row),
                label_x: i32::from(w - 2 - width),
                width,
            });
        }
        let mut input = |slot: usize, name: &'a str| {
            let width = (name.len() as u16).min(if named {
                w.saturating_sub(w / 2 + 5)
            } else {
                w.saturating_sub(9)
            });
            // Keep seed above feedback, regardless of map ordering.
            let row = if matches!(
                self.graph().primitive(&node.task),
                Some(Primitive::Loop { .. })
            ) {
                if name == "seed" { 2 } else { 4 }
            } else {
                2 + slot as i32 * 2
            };
            ports.push(Socket {
                hit: Hit::Input(i, slot),
                name,
                point: (0, port_row(row)),
                label_x: 2,
                width,
            });
        };
        for (slot, name) in inputs.keys().enumerate() {
            input(slot, name);
        }
        if inputs.is_empty() && expandable(&node.task) {
            input(0, "+ in");
        }
        ports
    }

    pub fn order(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        let count = self.graph().nodes.len();
        (0..count)
            .filter(|&i| i != self.selected)
            .chain((self.selected < count).then_some(self.selected))
    }

    pub fn hit(&self, view: View, (x, y): Point) -> Option<Hit> {
        for i in self.order().rev() {
            let node = &self.graph().nodes[i];
            let p = self.zoom.project(node.position.unwrap());
            let (col, row) = (x - p.x, y - p.y);
            let width = i32::from(self.zoom.width(view));
            let h = i32::from(self.zoom.height(card_height(self.graph(), node)));
            if !(0..width).contains(&col) || !(0..h).contains(&row) {
                continue;
            }
            if self.zoom.overview() {
                return Some(Hit::Card(i));
            }
            let ports = self.sockets(view, node, i);
            if let Some(port) = ports.iter().find(|s| s.contains((col, row))) {
                return Some(port.hit);
            }
            if matches!(
                self.mode,
                Mode::Wire {
                    from: Hit::Output(..),
                    ..
                }
            ) && !ports.iter().any(|s| matches!(s.hit, Hit::Input(..)))
            {
                // A source-only card still hides the cards beneath it.
                return None;
            }
            return Some(Hit::Card(i));
        }
        None
    }

    pub fn scene(&self, view: View) -> (Scene, Vec<&Node>) {
        let mut scene = Scene::default();
        let mut nodes = Vec::new();
        let mut sources = BTreeMap::new();
        let mut targets = BTreeMap::new();
        let mut start = None;
        let mut card = |i: usize, node: &Node, p: Position, selected: bool| {
            let p = self.zoom.project(p);
            let (x, y) = (p.x - self.camera.x, p.y - self.camera.y);
            let h = self.zoom.height(card_height(self.graph(), node));
            let mut sockets = Vec::new();
            for port in self.sockets(view, node, i) {
                let point = (x + port.point.0, y + port.point.1);
                if !self.zoom.overview() {
                    sockets.push(point);
                }
                let key = format!("{}.{}", node.id, port.name);
                if matches!(port.hit, Hit::Output(..)) {
                    sources.insert(key, point);
                } else {
                    targets.insert(key, point);
                }
                if let Mode::Wire { from, .. } = self.mode
                    && from == port.hit
                {
                    start = Some(point);
                }
            }
            let w = self.zoom.width(view);
            let (badge, tag) = self.card_labels(node, i, w);
            scene.cards.push(Card {
                x,
                y,
                w,
                h,
                accent: if selected { ACCENT } else { MUTED },
                badge,
                tag,
                selected,
                ports: sockets,
            });
        };
        for i in self.order() {
            let node = &self.graph().nodes[i];
            let mut p = node.position.unwrap();
            if let Some(Grab::Card {
                index,
                preview: Some(preview),
                ..
            }) = self.grab
                && index == i
            {
                p = preview;
            }
            if let Mode::Place {
                node: placed,
                moving: true,
            } = &self.mode
                && i == self.selected
            {
                p = placed.position.unwrap();
            }
            card(
                i,
                node,
                p,
                self.selected_wire.is_none()
                    && i == self.selected
                    && !matches!(self.mode, Mode::Place { moving: false, .. }),
            );
            nodes.push(node);
        }
        if let Mode::Place {
            node,
            moving: false,
        } = &self.mode
        {
            card(self.graph().nodes.len(), node, node.position.unwrap(), true);
            nodes.push(node);
        }
        let mut router = routes::Router::default();
        for edge in &self.graph().edges {
            let a = sources[&edge.from];
            let b = targets[&edge.to];
            let selected =
                self.selected_wire.is_none() && self.selected().is_ok_and(|n| edge.touches(&n.id));
            scene.wires.push(Wire {
                points: router.route(a, b, &scene.cards),
                color: if self.graph().feedback(edge) {
                    FEEDBACK
                } else if selected {
                    ACCENT
                } else {
                    MUTED
                },
            });
        }
        // Counted feedback connects real sockets but lives outside the
        // forward graph. A repeat without feedback has no data wire.
        for region in &self.graph().loops {
            if let Some(to) = &region.feedback {
                let from = sources[&format!("{}.out", region.end)];
                scene.wires.push(Wire {
                    points: router.route(from, targets[to], &scene.cards),
                    color: FEEDBACK,
                });
            }
        }
        if let Some(selected) = self.selected_wire
            && let Some(index) = self.wire_ids().position(|id| id == selected)
        {
            scene.wires[index].color = ACCENT;
        }
        if let Mode::Wire {
            from,
            tip: Some(tip),
        } = self.mode
            && let Some(anchor) = start
        {
            let cursor = (tip.0 - self.camera.x, tip.1 - self.camera.y);
            let (a, b) = if matches!(from, Hit::Output(..)) {
                (anchor, cursor)
            } else {
                (cursor, anchor)
            };
            scene.wires.push(Wire {
                points: router.route(a, b, &scene.cards),
                color: ACCENT,
            });
        }
        (scene, nodes)
    }
}
