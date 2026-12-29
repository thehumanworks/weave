//! Geometry in integer terminal cells. The canvas and both kinds of
//! pointer interaction share the same card order, ports and coordinates.
use super::view::{MINT, MUTED, accent};
use super::*;
use std::collections::BTreeMap;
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
        let w = if cols >= 112 { cols - 32 } else { cols };
        Self {
            cols,
            rows,
            w,
            y,
            h: rows.saturating_sub(y as u16 + 3),
        }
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
    Output(usize),
}

impl Hit {
    pub fn index(self) -> usize {
        match self {
            Self::Card(i) | Self::Input(i, _) | Self::Output(i) => i,
        }
    }
}

pub(super) const INPUT_WIDTH: u16 = CARD_WIDTH - 9;

fn port_row(i: usize) -> i32 {
    2 + 2 * i as i32
}

impl Editor {
    pub fn order(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        let count = self.graph().nodes.len();
        (0..count)
            .filter(|&i| i != self.selected)
            .chain((self.selected < count).then_some(self.selected))
    }

    pub fn hit(&self, (x, y): Point) -> Option<Hit> {
        for i in self.order().rev() {
            let node = &self.graph().nodes[i];
            let p = node.position.unwrap();
            let (col, row) = (x - p.x, y - p.y);
            let width = i32::from(CARD_WIDTH);
            let h = i32::from(card_height(self.graph(), node));
            if !(0..width).contains(&col) || !(0..h).contains(&row) {
                continue;
            }
            if col >= width - 5 && row.abs_diff(h / 2) <= 1 {
                return Some(Hit::Output(i));
            }
            let inputs = self.graph().inputs(&node.task)?;
            if inputs.is_empty() && !matches!(&node.task, Task::Primitive(p) if p.is_process()) {
                // It still covers cards beneath it, even when wiring.
                return (!matches!(self.mode, Mode::Wire { .. })).then_some(Hit::Card(i));
            }
            let slot = ((row - 1).max(0) as usize / 2).min(inputs.len().saturating_sub(1));
            let distance = row.abs_diff(port_row(slot));
            let label = inputs
                .keys()
                .nth(slot)
                .map_or(4, |name| name.len().min(INPUT_WIDTH as usize));
            if col < 4 && distance <= 1 || distance == 0 && col < 2 + label as i32 {
                return Some(Hit::Input(i, slot));
            }
            return Some(Hit::Card(i));
        }
        None
    }

    pub fn scene(&self) -> (Scene, Vec<&Node>) {
        let mut scene = Scene::default();
        let mut nodes = Vec::new();
        let mut sources = BTreeMap::new();
        let mut targets = BTreeMap::new();
        let mut card = |node: &Node, p: Position, selected: bool| {
            let (x, y) = (p.x - self.camera.x, p.y - self.camera.y);
            let h = card_height(self.graph(), node);
            let out = (x + i32::from(CARD_WIDTH) - 1, y + i32::from(h) / 2);
            let mut sockets = vec![out];
            sources.insert(format!("{}.out", node.id), out);
            for (i, name) in self.graph().inputs(&node.task).unwrap().keys().enumerate() {
                let pt = (x, y + port_row(i));
                targets.insert(format!("{}.{name}", node.id), pt);
                sockets.push(pt);
            }
            if sockets.len() == 1 && matches!(&node.task, Task::Primitive(p) if p.is_process()) {
                sockets.push((x, y + 2));
            }
            scene.cards.push(Card {
                x,
                y,
                w: CARD_WIDTH,
                h,
                accent: accent(node),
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
                node,
                p,
                i == self.selected && !matches!(self.mode, Mode::Place { moving: false, .. }),
            );
            nodes.push(node);
        }
        if let Mode::Place {
            node,
            moving: false,
        } = &self.mode
        {
            card(node, node.position.unwrap(), true);
            nodes.push(node);
        }
        let mut router = routes::Router::default();
        for edge in &self.graph().edges {
            let a = sources[&edge.from];
            let b = targets[&edge.to];
            let selected = self.selected().is_ok_and(|n| edge.touches(&n.id));
            scene.wires.push(Wire {
                points: router.route(a, b, &scene.cards),
                color: if selected { MINT } else { MUTED },
            });
        }
        if let Mode::Wire {
            from,
            tip: Some(tip),
        } = self.mode
        {
            let a = sources[&format!("{}.out", self.graph().nodes[from].id)];
            let b = (tip.0 - self.camera.x, tip.1 - self.camera.y);
            scene.wires.push(Wire {
                points: router.route(a, b, &scene.cards),
                color: MINT,
            });
        }
        (scene, nodes)
    }
}
