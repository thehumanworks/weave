//! Both renderers use one card scene. Labels and controls stay terminal
//! text, including in graphics mode. The toolbar also defines its hit boxes.
mod confirm;
mod mobile;
mod pages;
pub(super) use pages::Pages;
mod zoom;
use super::grid::Style;
use super::*;
use std::{borrow::Cow, ops::Range};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use weave::{
    model::{DataType, Decision, Definition, Primitive, Repeat},
    pixels::{Card, Scene},
    process::Stream,
};

pub(super) use weave::pixels::palette::{ACCENT, ACTIVE, BG, BORDER, CARD};

const VARIABLES_BACK: u16 = 6;
const PANEL: u32 = 0x101010;
const BUTTON: u32 = 0x232323;
const RULE: u32 = 0x393837;
const DOT: u32 = 0x343332;
pub(super) const INK: u32 = 0xfaf6f0;
pub(super) const MUTED: u32 = 0xb9b4ae;
pub(super) const DETAIL: u32 = 0xdcd6ce;
pub(super) const FEEDBACK: u32 = 0xffaba7;
const WARNING: u32 = 0xffc5a5;
const ERROR: u32 = 0xff6469;

fn style(fg: u32, bg: u32) -> Style {
    Style {
        fg,
        bg,
        bold: false,
    }
}
fn bold(fg: u32, bg: u32) -> Style {
    Style { fg, bg, bold: true }
}
fn state_color(label: &str) -> u32 {
    match label {
        "succeeded" | "undo done" => INK,
        "running" | "undoing" => ACCENT,
        "unknown" | "undo error" | "failed" | "limited" => ERROR,
        "blocked" | "cancelled" | "partial" | "no hook" | "undo wait" => WARNING,
        _ => MUTED,
    }
}

fn badge_style(selected: bool) -> Style {
    if selected {
        bold(BG, ACCENT)
    } else {
        style(MUTED, CARD)
    }
}

#[test]
fn labels_keep_contrast_on_cards_panels_and_buttons() {
    // Relative luminance in sRGB, before any terminal colour remapping.
    fn luminance(rgb: u32) -> f64 {
        let linear = |byte: u8| {
            let c = f64::from(byte) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let [_, r, g, b] = rgb.to_be_bytes();
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    }
    let check = |fg, bg, minimum| {
        let (a, b) = (luminance(fg), luminance(bg));
        let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
        assert!(
            ratio >= minimum,
            "{fg:06x} on {bg:06x} has contrast {ratio}"
        );
    };
    for fg in [INK, DETAIL, MUTED, ACCENT, FEEDBACK, ERROR, WARNING] {
        for bg in [BG, PANEL, CARD, ACTIVE] {
            check(fg, bg, 4.5);
        }
    }
    let badge = badge_style(true);
    check(badge.fg, badge.bg, 4.5);
    check(INK, BUTTON, 4.5);
    check(BORDER, CARD, 3.0);
}

fn kind(node: &Node) -> &str {
    match &node.task {
        Task::Primitive(p) => p.kind(),
        Task::Use { name } => name,
    }
}

// Stop at the first line break or over-wide character. Even an 8 MiB prompt
// only needs a card's worth of text to decide how to abbreviate it.
fn split_label(text: &str, width: u16) -> (&str, &str) {
    let mut left = usize::from(width);
    for (i, g) in text.grapheme_indices(true) {
        if g.contains(['\r', '\n']) {
            return text.split_at(i);
        }
        let n = if g.chars().any(char::is_control) {
            1
        } else {
            g.width()
        };
        let Some(rest) = left.checked_sub(n) else {
            return text.split_at(i);
        };
        left = rest;
    }
    (text, "")
}

fn preview(text: &str, width: u16) -> Cow<'_, str> {
    let (head, tail) = split_label(text, width);
    if tail.is_empty() {
        return Cow::Borrowed(head);
    }
    let (prefix, _) = split_label(head, width.saturating_sub(1));
    Cow::Owned(format!("{}…", prefix.trim_end()))
}

fn center(grid: &mut Grid, x: i32, y: i32, w: u16, label: &str, st: Style) {
    let gap = (w as usize).saturating_sub(label.width()) / 2;
    grid.text(x + gap as i32, y, w, label, st);
}

impl View {
    fn buttons(self, e: &Editor) -> Vec<(&'static str, Action)> {
        use Action::*;
        match &e.mode {
            Mode::Canvas if e.selected_wire.is_some() => {
                let label = if self.cols >= 42 {
                    "Delete wire"
                } else {
                    "Delete"
                };
                vec![("Back", Back), (label, Delete)]
            }
            Mode::Canvas => {
                // A repeat tap, even after a fast finish, opens inspection.
                // A separate header target can stop work while it is live.
                let result = e.live.show_result();
                let primary = if result {
                    ("View", Inspect)
                } else {
                    ("Run", Run)
                };
                if e.phone && !e.graph().nodes.is_empty() {
                    let mut buttons = vec![("↑", MobileBy(-1)), ("↓", MobileBy(1)), ("Add", Add)];
                    if self.cols >= 30 {
                        buttons.push(("Edit", Edit));
                    }
                    buttons.extend([("Menu", Menu), ("Save", Save), primary]);
                    return buttons;
                }
                if self.cols >= 68 {
                    vec![
                        ("Add  a", Add),
                        ("Nodes  n", Nodes),
                        ("Wire  w", Wire),
                        ("Edit  e", Edit),
                        ("Menu", Menu),
                        ("Save  s", Save),
                        if result {
                            ("View  i", Inspect)
                        } else {
                            ("Run  r", Run)
                        },
                    ]
                } else {
                    let mut items = vec![("Add", Add)];
                    if self.cols >= 30 {
                        items.extend([("Find", Nodes), ("Wire", Wire)]);
                    }
                    items.extend([("Menu", Menu), ("Save", Save), primary]);
                    items
                }
            }
            Mode::Secret(_) => vec![
                ("Back", Back),
                ("Clear", Credential(credential::Credential::Clear)),
                ("Save", Credential(credential::Credential::Save)),
            ],
            Mode::Pan => vec![
                ("Back", Back),
                ("←", PanBy(-4, 0)),
                ("↑", PanBy(0, -2)),
                ("↓", PanBy(0, 2)),
                ("→", PanBy(4, 0)),
            ],
            Mode::Recheck(_) => vec![("Back", Back)],
            Mode::Menu(m) if m.kind == MenuKind::Confirm => vec![("Back", Back)],
            Mode::Menu(m) if m.instruction.is_some() => {
                if m.items.len() > self.page() {
                    vec![("Prev", Page(-1)), ("Next", Page(1))]
                } else {
                    vec![]
                }
            }
            Mode::Menu(m) if m.kind == MenuKind::Proposals => {
                let mut buttons = vec![
                    ("Back", Back),
                    ("Refresh", Proposals(proposals::Command::List)),
                ];
                if m.items.len() > self.page() {
                    buttons.extend([("↑", Page(-1)), ("↓", Page(1))]);
                }
                buttons
            }
            Mode::Menu(m) if matches!(m.kind, MenuKind::Triggers | MenuKind::Activity) => {
                let mut buttons = vec![("Back", Back)];
                if m.items.len() > self.page() {
                    let compact = m.kind == MenuKind::Activity && self.cols < 32;
                    buttons.extend([
                        (if compact { "↑" } else { "Prev" }, Page(-1)),
                        (if compact { "↓" } else { "Next" }, Page(1)),
                    ]);
                }
                buttons.push((
                    if m.kind == MenuKind::Activity {
                        "Refresh"
                    } else {
                        "Activity"
                    },
                    Activity,
                ));
                buttons
            }
            Mode::Menu(m) if m.items.len() > self.page() => {
                vec![("Back", Back), ("Prev", Page(-1)), ("Next", Page(1))]
            }
            Mode::Menu(_) => vec![("Back", Back)],
            Mode::Edit(edit::Field::Instruction, _) if e.wired_inputs().next().is_some() => vec![
                (if self.cols < 28 { "Back" } else { "Cancel" }, Back),
                ("Apply", Apply),
                ("Clear", Clear),
                ("Vars", Variables),
            ],
            Mode::Edit(edit::Field::Workflow(_), _) => vec![
                ("Back", Back),
                ("Apply", Apply),
                (
                    if self.cols < 30 { "↑" } else { "Up" },
                    File(browser::File::Scroll(Key::Up)),
                ),
                (
                    if self.cols < 30 { "↓" } else { "Down" },
                    File(browser::File::Scroll(Key::Down)),
                ),
                ("Clr", Clear),
            ],
            Mode::Edit(_, _) => vec![
                (if self.cols < 28 { "Back" } else { "Cancel" }, Back),
                ("Apply", Apply),
                ("Clear", Clear),
                (if self.cols < 32 { "Copy" } else { "Copy ^O" }, Copy),
            ],
            Mode::Place { .. } => vec![
                (if self.cols < 24 { "Back" } else { "Cancel" }, Back),
                (
                    if self.cols < 32 {
                        "Place"
                    } else {
                        "Place here"
                    },
                    Place,
                ),
            ],
            Mode::Wire { from, .. } => vec![
                ("Cancel", Back),
                (
                    if matches!(from, Hit::Input(..)) {
                        "Sources"
                    } else {
                        "Targets"
                    },
                    Targets(*from),
                ),
            ],
            // Keep Apply left of the canvas Save and Run targets.
            // A fast worker can finish between two taps of the same cell.
            Mode::Proposal(panel) => {
                use proposals::Command;
                use weave::approval::Resolution;
                let page = self.reading_area().3.saturating_sub(1) as isize;
                let mut buttons = vec![("Back", Back)];
                if let Some(operation) = panel.operation() {
                    let label = match operation {
                        Resolution::Allow => "Grant",
                        Resolution::Revoke => "Revoke",
                    };
                    buttons.push((label, Proposals(Command::Confirm)));
                }
                buttons.push((if self.cols < 30 { "↑" } else { "Up" }, Scroll(-page)));
                buttons.push((if self.cols < 30 { "↓" } else { "Down" }, Scroll(page)));
                if panel.operation().is_none() {
                    if panel.can_allow() {
                        buttons.push(("Allow", Proposals(Command::Ask(Resolution::Allow))));
                    }
                    buttons.push(("Revoke", Proposals(Command::Ask(Resolution::Revoke))));
                }
                buttons
            }
            Mode::Review(r) if r.decision.is_some() => vec![
                ("Back", Back),
                (
                    if matches!(r.decision, Some(runs::Decision::Delete)) {
                        "Delete"
                    } else {
                        "Apply"
                    },
                    Confirm,
                ),
                ("Up", Scroll(-(self.page() as isize))),
                ("Down", Scroll(self.page() as isize)),
            ],
            Mode::Help(guide) => {
                let [first, second] = guide.others();
                vec![
                    ("Back", Back),
                    ("Up", Scroll(-(self.page() as isize))),
                    ("Down", Scroll(self.page() as isize)),
                    (first.label(), Help(first)),
                    (second.label(), Help(second)),
                ]
            }
            Mode::Binding(panel) => {
                let mut buttons = vec![
                    ("Back", Back),
                    ("Up", Scroll(-(self.page() as isize))),
                    ("Down", Scroll(self.page() as isize)),
                ];
                if panel.value.is_some() {
                    buttons.push(("Copy", Copy));
                }
                buttons
            }
            Mode::Inspect => vec![
                ("Back", Back),
                (
                    if self.cols < 30 { "↑" } else { "Up" },
                    Scroll(-(self.page() as isize)),
                ),
                (
                    if self.cols < 30 { "↓" } else { "Down" },
                    Scroll(self.page() as isize),
                ),
                ("Copy", Copy),
                (if self.cols < 30 { "More" } else { "Blocks" }, Blocks),
            ],
            Mode::Review(r) if r.combine.is_some() => vec![
                ("Back", Back),
                ("Up", Scroll(-(self.page() as isize))),
                ("Down", Scroll(self.page() as isize)),
                ("Combine", File(browser::File::Combine)),
            ],
            Mode::Review(r) if r.command.is_some() => vec![
                ("Back", Back),
                ("Up", Scroll(-(self.page() as isize))),
                ("Down", Scroll(self.page() as isize)),
                ("Copy", Copy),
            ],
            Mode::Review(_) => vec![
                ("Back", Back),
                ("Up", Scroll(-(self.page() as isize))),
                ("Down", Scroll(self.page() as isize)),
            ],
        }
    }

    // Reserve space for words in tight footers. Both painting and taps use
    // these edges, including the two-line target around each arrow.
    fn footer_edge(self, e: &Editor, i: usize, count: usize) -> usize {
        let w = usize::from(self.cols);
        if w < 36
            && count == 4
            && matches!(&e.mode, Mode::Menu(m) if matches!(m.kind, MenuKind::Triggers | MenuKind::Activity))
        {
            return [0, (w - 8) / 3, 2 * (w - 8) / 3, w - 8, w][i];
        }
        if matches!(&e.mode, Mode::Review(r) if r.combine.is_some()) && w < 32 {
            // Keep the request at the right, disjoint from Apply.
            return [0, 5, (w - 3) / 2, w - 8, w][i];
        }
        // The same cells are still under the finger on the next frame.
        // Leave the right side inert when a tap returns to the canvas.
        if count == 1 && matches!(e.mode, Mode::Menu(_) | Mode::Recheck(_)) {
            return [0, w / 4][i];
        }
        if matches!(e.mode, Mode::Place { .. })
            || matches!(e.mode, Mode::Canvas) && e.selected_wire.is_some()
        {
            let split = if w >= 32 {
                (w / 4).min(w / 2 - 10)
            } else {
                w / 4
            };
            return [0, split, w / 2][i];
        }
        // Asking to allow or revoke is on the right. Confirm on the left.
        // A second tap in any cell of either request must not grant consent.
        if let Mode::Proposal(panel) = &e.mode
            && w < 30
        {
            return match panel.operation() {
                Some(weave::approval::Resolution::Allow) => [0, 5, 10, 10 + (w - 10) / 2, w][i],
                Some(weave::approval::Resolution::Revoke) => [0, 5, 12, 12 + (w - 12) / 2, w][i],
                None if panel.can_allow() => [0, 5, (w - 7) / 2, w - 12, w - 6, w][i],
                None => [0, 5, (w - 1) / 2, w - 6, w][i],
            };
        }
        if matches!(&e.mode, Mode::Menu(m) if m.kind == MenuKind::Proposals) {
            // Keep Refresh under the previous Grant or Revoke, including
            // when a short list needs no paging controls.
            if count == 2 {
                return [0, if w < 30 { 5 } else { w / 4 }, w][i];
            }
            if w < 32 {
                return [0, 5, 13, 13 + (w - 13) / 2, w][i];
            }
        }
        if matches!(e.mode, Mode::Canvas) && e.phone && self.cols < 30 && count == 6 {
            let w = usize::from(self.cols);
            let arrow = w / 8;
            return match i {
                0..=2 => i * arrow,
                _ => 2 * arrow + (i - 2) * (w - 2 * arrow) / 4,
            };
        }
        if matches!(e.mode, Mode::Edit(edit::Field::Workflow(_), _)) && self.cols < 30 {
            let w = usize::from(self.cols);
            return [0, w / 4, w / 2, w * 2 / 3, w * 5 / 6, w][i];
        }
        let x = i * usize::from(self.cols) / count;
        if matches!(e.mode, Mode::Inspect) && i == 3 && self.cols < 25 {
            x - 1
        } else {
            x
        }
    }

    // Stop can disappear between presses. Keep Copy fixed at the right
    // edge, so the old Stop cells simply become part of the title.
    fn edit_stop(self, e: &Editor) -> Option<(i32, u16)> {
        if !matches!(e.mode, Mode::Edit(..)) || !e.live.running() {
            return None;
        }
        let end = self.cols - self.panel_button(e).map_or(0, |b| b.0);
        Some((i32::from(end - 6), 6))
    }

    // Keep navigation and preview at the top, away from the bottom
    // Apply target. A second tap here can never confirm a retry.
    fn panel_button(self, e: &Editor) -> Option<(u16, &'static str, Action)> {
        let copy = if self.cols < 28 {
            (6, "Copy", Action::Copy)
        } else {
            (8, "Copy ^O", Action::Copy)
        };
        match e.mode {
            // Keep the first-page targets for Runs, Triggers and Loops.
            Mode::Menu(ref m) if m.kind == MenuKind::Workflow => Some((
                12,
                "P Proposals",
                Action::Proposals(proposals::Command::List),
            )),
            Mode::Edit(edit::Field::Workflow(_), _) => Some(copy),
            Mode::Edit(edit::Field::Instruction, _) if e.wired_inputs().next().is_some() => {
                Some(copy)
            }
            Mode::Inspect => {
                let (key, action) = e.inspector_action()?;
                let label = match (key, &action, self.cols >= 32) {
                    ('f', _, true) => "Inspect Cause f",
                    ('f', _, false) => "Cause f",
                    (_, Action::FailedSteps, true) => "Failed steps s",
                    (_, Action::FailedSteps, false) => "Steps s",
                    (_, _, true) => "Preview Retry s",
                    (_, _, false) => "Retry s",
                };
                Some((label.width() as u16 + 1, label, action))
            }
            _ => None,
        }
    }

    fn reading_area(self) -> (i32, i32, u16, u16) {
        if self.rows < 12 || self.cols < 26 {
            (1, 1, self.cols - 2, self.rows - 4)
        } else {
            (2, 2, self.cols - 4, self.rows - 5)
        }
    }

    // Reserve the same cells for header labels and touch targets.
    fn view_buttons(self, e: &Editor) -> Vec<(i32, u16, String, Action)> {
        if !matches!(e.mode, Mode::Canvas) {
            return Vec::new();
        }
        let running = e.live.running();
        let right = i32::from(self.cols) - if running { 15 } else { 7 };
        let mut buttons = Vec::new();
        if self.cols >= 112 && !e.sidebar {
            let left = right - if e.phone { 8 } else { 16 };
            buttons.push((left - 12, 11, "Inspect I".into(), Action::Sidebar));
        }
        if e.phone {
            let width = if right >= 12 { 8 } else { 6 };
            buttons.push((right - width, width as u16, "Canvas".into(), Action::Mobile));
        } else if self.cols < 35 && (e.zoom == Zoom::Normal || running) {
            buttons.push((right - 4, 4, "Flow".into(), Action::Mobile));
        } else if right < 20 {
            buttons.extend([
                (right - 13, 2, "−".into(), Action::Zoom(-1)),
                (
                    right - 11,
                    4,
                    format!("{}%", e.zoom.percent()),
                    Action::Zoom(0),
                ),
                (right - 7, 2, "+".into(), Action::Zoom(1)),
                (right - 5, 5, "Flow".into(), Action::Mobile),
            ]);
        } else {
            buttons.extend([
                (right - 16, 3, "−".into(), Action::Zoom(-1)),
                (
                    right - 13,
                    5,
                    format!("{}%", e.zoom.percent()),
                    Action::Zoom(0),
                ),
                (right - 8, 3, "+".into(), Action::Zoom(1)),
                (right - 5, 5, "Flow".into(), Action::Mobile),
            ]);
        }
        if running {
            buttons.push((i32::from(self.cols) - 6, 6, "Stop".into(), Action::Stop));
        }
        buttons
    }

    // Share cell ranges with hit testing. Keep the entire two-row target.
    fn sidebar_buttons(self) -> [(i32, u16, &'static str, Action); 3] {
        let x = i32::from(self.w);
        [
            (x, 12, "INSPECT ↗", Action::Inspect),
            (x + 12, 10, "Copy c", Action::Copy),
            (x + 22, 10, "Hide I", Action::Sidebar),
        ]
    }

    fn menu_left(self) -> i32 {
        i32::from(self.cols.saturating_sub(56)) / 2
    }

    // A second tap on Starters must miss both choices (rows 2–5).
    fn starter_button(self, e: &Editor) -> Option<(i32, i32, u16, u16)> {
        if !matches!(e.mode, Mode::Canvas) || !e.can_start() {
            return None;
        }
        let top = if self.h <= 5 {
            self.y
        } else {
            (self.y + i32::from(self.h) / 2 + 1).max(6)
        };
        let height = if top > 5 && top + 1 < self.y + i32::from(self.h) {
            2
        } else {
            1
        };
        Some((i32::from(self.w - 18) / 2, top, 18, height))
    }

    pub(super) fn conflict_at(self, e: &Editor, (x, y): Point) -> bool {
        e.file_conflict
            && matches!(e.mode, Mode::Canvas)
            && y == self.bar() - 1
            && (1..=e.message.width() as i32).contains(&x)
    }

    pub fn button_at(self, e: &Editor, (x, y): Point) -> Option<Action> {
        if x < 0 || x >= i32::from(self.cols) || y < 0 || y >= i32::from(self.rows) {
            return None;
        }
        if y >= self.bar() {
            let buttons = self.buttons(e);
            let n = buttons.len();
            return buttons
                .into_iter()
                .enumerate()
                .find_map(|(i, (_, action))| {
                    ((x as usize) < self.footer_edge(e, i + 1, n)).then_some(action)
                });
        }
        if matches!(e.mode, Mode::Recheck(_)) {
            let (left, width) = self.recheck_button();
            return ((2..4).contains(&y) && (left..left + i32::from(width)).contains(&x))
                .then_some(Action::Recheck);
        }
        if matches!(e.mode, Mode::Canvas) {
            if self.conflict_at(e, (x, y)) {
                return Some(if e.doc.is_published() {
                    Action::File(browser::File::Compare)
                } else {
                    Action::Field(Field::Workflow(browser::PathField::Duplicate))
                });
            }
            if let Some((left, top, w, h)) = self.starter_button(e)
                && (left..left + i32::from(w)).contains(&x)
                && (top..top + i32::from(h)).contains(&y)
            {
                return Some(Action::Starters);
            }
            for (left, width, _, action) in self.view_buttons(e) {
                if (left..left + i32::from(width)).contains(&x) && y == 0 {
                    return Some(action);
                }
            }
            if y < self.y && (e.phone || y != 0) {
                return None;
            }
        }
        if y == 0
            && let Some((left, width)) = self.edit_stop(e)
            && (left..left + i32::from(width)).contains(&x)
        {
            return Some(Action::Stop);
        }
        if y == 0
            && let Some((width, _, action)) = self.panel_button(e)
            && x >= i32::from(self.cols - width)
        {
            return Some(action);
        }
        if let Mode::Menu(m) = &e.mode {
            if m.instruction.is_some() && y < 2 && x < i32::from(VARIABLES_BACK) {
                return Some(Action::Back);
            }
            if m.kind == MenuKind::Confirm {
                return self.confirm_hit(m, (x, y));
            }
            if (self.menu_left()..self.menu_left() + i32::from(self.cols.min(56))).contains(&x)
                && y >= 2
            {
                let row = (y - 2) as usize / 2;
                let start = m.focus / self.page() * self.page();
                if row < self.page() {
                    return m.items.get(start + row).map(|i| i.2.clone());
                }
            }
        } else if matches!(e.mode, Mode::Canvas)
            && y < self.y
            && x >= i32::from(self.cols) - 6
            && !e.live.show_result()
            && e.renderer != Renderer::TextOnly
        {
            return Some(Action::ToggleRenderer);
        } else if matches!(e.mode, Mode::Canvas)
            && x >= i32::from(self.w)
            && y >= self.y
            && y < self.bar() - 1
        {
            if y < self.y + 2 {
                for (left, width, _, action) in self.sidebar_buttons() {
                    if (left..left + i32::from(width)).contains(&x) {
                        return Some(action);
                    }
                }
            }
            return Some(Action::Inspect);
        }
        None
    }
}

impl Editor {
    fn counted_loop(&self, id: &str) -> Option<(usize, &Repeat)> {
        let &index = self.draft.repeat_members.get(id)?;
        Some((index + 1, &self.graph().loops[index]))
    }

    pub fn draw(&mut self, view: View, size: Size, pixels: &mut Pixels, out: &mut Vec<u8>) -> Grid {
        let mut grid = Grid::new(view.cols, view.rows, style(INK, BG));
        let canvas = matches!(
            self.mode,
            Mode::Canvas | Mode::Pan | Mode::Place { .. } | Mode::Wire { .. }
        );

        let mobile = matches!(self.mode, Mode::Canvas) && self.phone;
        let kitty = self.renderer == Renderer::Kitty && !mobile;
        if !kitty || !canvas || !view.usable() {
            pixels.clear(out);
        }
        if !view.usable() {
            grid.text(0, 0, view.cols, "Resize to 22 × 9", bold(WARNING, BG));
            return grid;
        }
        if canvas {
            let graphic = if mobile {
                self.mobile_first = self.draw_mobile(&mut grid, view);
                false
            } else {
                let (mut scene, nodes) = self.scene(view);
                // Paint the selected branch over shared trunks in both renderers.
                if let Some(id) = self.selected_wire
                    && let Some(index) = self.wire_ids().position(|wire| wire == id)
                {
                    scene.wires[index..].rotate_left(1);
                }
                let painted =
                    kitty && pixels.paint(out, &scene, size, (0, view.y as u16, view.w, view.h));
                self.draw_scene(&mut grid, view, &scene, nodes, painted);
                painted
            };
            if view.w < view.cols {
                let x = i32::from(view.w);
                grid.fill(x, view.y, 32, view.h, style(INK, PANEL));
                if matches!(self.mode, Mode::Canvas) {
                    for (left, width, label, _) in view.sidebar_buttons() {
                        let st = bold(INK, BUTTON);
                        grid.fill(left, view.y, width - 1, 2, st);
                        center(&mut grid, left, view.y + 1, width - 1, label, st);
                    }
                } else {
                    grid.text(x + 2, view.y + 1, 28, "INSPECT", bold(MUTED, PANEL));
                }
                self.details(
                    &mut grid,
                    (x + 2, view.y + 3, 28, view.h.saturating_sub(4)),
                    PANEL,
                    0,
                    &mut Pages::default(),
                );
            }
            self.header(&mut grid, view, graphic);
        } else {
            self.panel(&mut grid, view);
        }
        self.toolbar(&mut grid, view);
        grid
    }

    fn header(&self, g: &mut Grid, v: View, graphic: bool) {
        g.fill(0, 0, v.cols, v.y as u16, style(INK, PANEL));
        let wide = v.cols >= 72;
        let filename = browser::label(Path::new(self.doc.path().file_name().unwrap_or_default()));
        let scope = if crate::store::is_global(self.doc.path()) {
            "Global · "
        } else {
            ""
        };
        let modified = if self.dirty() { "* " } else { "" };
        if v.cols >= 30 {
            g.text(1, 0, 1, "◆", bold(ACCENT, PANEL));
        }
        if wide {
            g.text(3, 0, 5, "WEAVE", bold(INK, PANEL));
        }
        let start = if wide {
            11
        } else if v.cols < 30 {
            1
        } else {
            3
        };
        let status = if self.live.running() {
            "RUNNING"
        } else if matches!(self.mode, Mode::Canvas) && self.phone {
            "FLOW"
        } else if graphic {
            "KITTY"
        } else {
            "TEXT"
        };
        let buttons = v.view_buttons(self);
        let stop_width = if self.live.running() && matches!(self.mode, Mode::Canvas) {
            6
        } else {
            0
        };
        let status_x = v.cols - (status.len() as u16 + 1 + stop_width);
        let limit = buttons
            .first()
            .map_or(status_x, |(x, _, _, _)| (*x).max(0) as u16)
            .min(status_x);
        let mut right = limit;
        if wide {
            let feedback = self
                .graph()
                .loops
                .iter()
                .filter(|r| r.feedback.is_some())
                .count();
            let counts = format!(
                "{} nodes   {} wires  ",
                self.graph().nodes.len(),
                self.graph().edges.len() + feedback
            );
            right = limit.saturating_sub(counts.len() as u16);
            g.text(right.into(), 0, limit - right, &counts, style(MUTED, PANEL));
        }
        let space = right.saturating_sub(start as u16 + 1);
        g.text(
            start,
            0,
            space,
            &preview(&format!("{modified}{scope}{filename}"), space),
            bold(INK, PANEL),
        );
        g.text(
            status_x.into(),
            0,
            status.len() as u16,
            status,
            style(if self.live.running() { ACCENT } else { MUTED }, PANEL),
        );
        for (x, w, label, action) in buttons {
            let st = match action {
                Action::Stop => bold(BG, ACCENT),
                Action::Mobile => bold(ACCENT, ACTIVE),
                _ => bold(INK, BUTTON),
            };
            g.fill(x, 0, w, 1, st);
            center(g, x, 0, w, &label, st);
        }
        if self.dirty() && space < 2 {
            g.text(0, 0, 1, "*", bold(WARNING, PANEL));
        }
        if v.y == 2 {
            g.text(
                0,
                1,
                v.cols,
                &"─".repeat(v.cols as usize),
                style(RULE, PANEL),
            );
            if wide {
                g.text(1, 1, 7, "───────", style(ACCENT, PANEL));
            }
        }
    }

    fn toolbar(&self, g: &mut Grid, v: View) {
        let y = v.bar();
        g.fill(0, y - 1, v.cols, 3, style(INK, PANEL));
        let hint = if !self.message.is_empty() {
            self.message.clone()
        } else if let Some(wire) = self.selected_wire {
            format!("{} · Delete · Esc back", wire.label(self.graph()))
        } else if matches!(self.mode, Mode::Canvas)
            && let Some(summary) = self.live.summary(v.cols)
        {
            summary
        } else {
            match &self.mode {
                Mode::Canvas if self.live.running() && v.cols < 34 => "View · live output".into(),
                Mode::Canvas if self.live.running() => "Running · Enter shows live output".into(),
                Mode::Canvas if !self.draft.missing.is_empty() => {
                    format!("Open input · {}", self.draft.missing[0])
                }
                Mode::Canvas if self.graph().nodes.is_empty() => "Tap Add or press a".into(),
                Mode::Canvas if self.phone && v.cols < 34 => "Tap again to inspect".into(),
                Mode::Canvas if self.phone => "Swipe ↕ · tap again to inspect".into(),
                Mode::Canvas if self.zoom.overview() => "Tap a card to zoom in".into(),
                Mode::Canvas if v.cols < 28 => "Tap either port".into(),
                Mode::Canvas if v.cols < 64 => "Tap either port · ? help".into(),
                Mode::Canvas => {
                    "Tab select    Arrows move    Enter inspect    Space menu    ? help    q quit"
                        .into()
                }
                Mode::Wire { from, .. } => {
                    let action = if matches!(from, Hit::Input(..)) {
                        "Tap output →"
                    } else {
                        "Tap input ←"
                    };
                    format!("{action} {}", self.port_label(*from))
                }
                Mode::Secret(_) => "Enter save · Esc back".into(),
                Mode::Pan => "Pan · arrows or drag".into(),
                Mode::Place { .. } => "Tap canvas or press Enter".into(),
                Mode::Menu(m) if matches!(m.items.first(), Some((_, _, Action::Capture))) => {
                    "✓ include · ○ input · g save".into()
                }
                Mode::Recheck(_) => "Esc back · a review".into(),
                Mode::Menu(m) if m.kind == MenuKind::Confirm => {
                    format!("Enter · {}", m.items[m.focus].1)
                }
                Mode::Menu(m) if m.kind == MenuKind::Proposals && m.items.is_empty() => {
                    "P refresh · Esc back".into()
                }
                Mode::Menu(m) if m.kind == MenuKind::Proposals => {
                    format!("{}/{} · P refresh", m.focus + 1, m.items.len())
                }
                Mode::Menu(m) if m.kind == MenuKind::Activity => {
                    if v.cols >= 32 {
                        "Listener unknown · A refresh".into()
                    } else {
                        "Listener unknown".into()
                    }
                }
                Mode::Menu(m) if v.cols < 32 => {
                    format!("{}/{} · ↑↓ · Enter", m.focus + 1, m.items.len())
                }
                Mode::Menu(m) => format!("↑↓ select · Enter · {}/{}", m.focus + 1, m.items.len()),
                Mode::Edit(Field::Instruction, _) if self.wired_inputs().next().is_some() => {
                    if v.cols < 40 {
                        "Tab vars  Enter apply".into()
                    } else {
                        "Tab vars · Enter apply · ^N new line · ^U clear · Esc cancel".into()
                    }
                }
                Mode::Edit(Field::Trigger(triggers::Setting::Cron(_)), _) => {
                    "Min Hour Day Mon DOW · UTC".into()
                }
                Mode::Edit(Field::Trigger(triggers::Setting::Id(_)), _) => {
                    "Unique ID · ^U clear".into()
                }
                Mode::Edit(Field::Timeout, _) => "Blank = no timeout · 1–86400000 ms".into(),
                Mode::Edit(Field::Repeats(_), input) => {
                    input.value().trim().parse::<u8>().map_or_else(
                        |_| "0–255 extra passes".into(),
                        |n| format!("{} total · Enter", u16::from(n) + 1),
                    )
                }
                Mode::Edit(_, _) => "Enter apply · ^N new line · ^U clear · Esc cancel".into(),
                Mode::Proposal(p) if p.operation().is_some() => "y confirm · Esc back".into(),
                Mode::Proposal(p) if p.can_allow() => "a allow · x revoke".into(),
                Mode::Proposal(_) => "x revoke · P refresh".into(),
                Mode::Review(r) if matches!(r.decision, Some(runs::Decision::Delete)) => {
                    "y delete · Esc back".into()
                }
                Mode::Review(r) if r.decision.is_some() => "y apply · Esc cancel".into(),
                Mode::Help(_) => "↑↓ scroll · Tab page".into(),
                Mode::Binding(p) if p.value.is_some() => "c copy original".into(),
                Mode::Binding(_) => "↑↓ scroll · Esc back".into(),
                Mode::Inspect
                    if self
                        .selected()
                        .is_ok_and(|n| self.live.event_input.as_ref() == Some(&n.id)) =>
                {
                    "c event · C blocks".into()
                }
                Mode::Inspect if self.has_inputs() && v.cols >= 42 => {
                    "b inputs · c copy · C blocks · ↑↓ scroll".into()
                }
                Mode::Inspect if self.has_inputs() => "b inputs · C blocks".into(),
                Mode::Inspect if v.cols >= 42 => "c copy · C blocks · ↑↓ scroll · Esc back".into(),
                Mode::Inspect => "c copy · C blocks".into(),
                Mode::Review(r) if r.combine.is_some() => "m combine · Esc back".into(),
                Mode::Review(r) if r.command.is_some() => "c copy preview cmd".into(),
                Mode::Review(_) => "↑↓ scroll · Esc back".into(),
            }
        };
        let tone = if self.error || hint.contains(" failed") || hint.contains(" limited") {
            ERROR
        } else if self.live.running() {
            ACCENT
        } else if hint.starts_with("Run complete") {
            INK
        } else {
            MUTED
        };
        g.text(1, y - 1, v.cols - 1, &hint, style(tone, PANEL));
        if self.file_conflict && matches!(self.mode, Mode::Canvas) {
            if self.doc.is_published() {
                g.text(12, y - 1, 9, "O compare", bold(BG, ACCENT));
            } else {
                g.text(14, y - 1, 8, "b c copy", bold(BG, ACCENT));
            }
        }
        let buttons = v.buttons(self);
        let n = buttons.len();
        for (i, (label, action)) in buttons.into_iter().enumerate() {
            let x = v.footer_edge(self, i, n);
            let w = (v.footer_edge(self, i + 1, n) - x) as u16;
            let st = match action {
                Action::Stop
                | Action::Confirm
                | Action::Delete
                | Action::Proposals(proposals::Command::Confirm) => bold(BG, ACCENT),
                Action::Run | Action::Place | Action::Apply | Action::Targets(_) => bold(BG, INK),
                Action::Inspect if matches!(self.mode, Mode::Canvas) => bold(BG, INK),
                Action::Add => bold(ACCENT, ACTIVE),
                _ => bold(INK, BUTTON),
            };
            let pad = u16::from(w as usize > label.width() && i + 1 < n);
            // At 22 columns the adjacent Save target has no spare cell.
            let gap =
                u16::from(matches!(action, Action::Inspect) && w as usize == label.width() + 1);
            g.fill(x as i32, y, w - pad, 2, st);
            center(g, x as i32 + i32::from(gap), y, w - pad - gap, label, st);
        }
    }

    fn draw_empty(&self, g: &mut Grid, v: View) {
        let mid = v.y + i32::from(v.h) / 2;
        if let Some((x, y, w, h)) = v.starter_button(self) {
            let button = bold(ACCENT, ACTIVE);
            g.fill(x, y, w, h, button);
            center(g, x, y, w, "S  Starters", button);
            if y == v.y {
                center(g, 0, y + 1, v.w, "Edit an example", style(MUTED, BG));
                center(g, 0, y + 3, v.w, "Start with a node", bold(INK, BG));
            } else {
                center(g, 0, mid - 2, v.w, "Start with a node", bold(INK, BG));
                center(g, 0, mid - 1, v.w, "or edit an example", style(MUTED, BG));
            }
        } else {
            center(g, 0, mid - 1, v.w, "◆  WEAVE", bold(ACCENT, BG));
            center(g, 0, mid + 1, v.w, "Start with a node", bold(INK, BG));
        }
    }

    fn draw_scene(&self, g: &mut Grid, v: View, scene: &Scene, nodes: Vec<&Node>, graphic: bool) {
        if nodes.is_empty() {
            self.draw_empty(g, v);
            return;
        }
        // Keep the backdrop in the text grid. Only the rectangle spanned
        // by cards and connectors needs transmitting as pixels.
        for y in (0..v.h).step_by(2) {
            for x in (0..v.w).step_by(4) {
                g.text(x.into(), i32::from(y) + v.y, 1, "·", style(DOT, BG));
            }
        }
        for (x, y, ch, color) in routes::lines(&scene.wires, v.w, v.h) {
            let mut buf = [0; 4];
            let label = if graphic {
                " "
            } else {
                ch.encode_utf8(&mut buf)
            };
            g.text(x, y + v.y, 1, label, style(color, BG));
        }
        // The selected card is drawn last. Its number always follows file order.
        let numbers = self.order().chain([self.graph().nodes.len()]);
        for ((card, node), index) in scene.cards.iter().zip(nodes).zip(numbers) {
            if card.x >= i32::from(v.w)
                || card.y >= i32::from(v.h)
                || card.x + i32::from(card.w) <= 0
                || card.y + i32::from(card.h) <= 0
            {
                continue;
            }
            self.draw_card(g, v, node, index, card, graphic);
        }
    }

    // Keep the text and the clear space in the Kitty outline aligned at
    // every zoom. The smallest overview still fits "#256+255".
    pub(super) fn card_labels(
        &self,
        node: &Node,
        index: usize,
        w: u16,
    ) -> (Range<u16>, Range<u16>) {
        let digits = (index + 1).ilog10() as u16 + 1;
        let badge = if w < CARD_WIDTH {
            0..1 + digits
        } else {
            2..5 + digits
        };
        let tag = match self.counted_loop(&node.id) {
            None => 0..0,
            Some((number, region)) => {
                let (end, reserve, pad) = if w < CARD_WIDTH {
                    (w, 4, 0)
                } else {
                    (w - 1, 11, 2)
                };
                let len = loop_tag(node, number, region, usize::from(w - reserve)).len() as u16;
                end - len - pad..end
            }
        };
        (badge, tag)
    }

    fn draw_card(&self, g: &mut Grid, v: View, node: &Node, index: usize, c: &Card, graphic: bool) {
        let (x, y) = (c.x, c.y + v.y);
        let bg = if c.selected { ACTIVE } else { CARD };
        let w = i32::from(c.w);
        let h = i32::from(c.h);
        let rim = style(if c.selected { ACCENT } else { BORDER }, bg);
        g.fill(x, y, c.w, c.h, style(INK, bg));
        let label = if c.selected && matches!(self.mode, Mode::Place { .. }) {
            "placing"
        } else {
            self.live.label(&node.id)
        };
        let overview = c.w < CARD_WIDTH;
        if !graphic && !overview {
            for dy in 1..h - 1 {
                g.text(x, y + dy, 1, "│", rim);
                g.text(x + w - 1, y + dy, 1, "│", rim);
            }
            let line = "─".repeat(c.w as usize - 2);
            g.text(x, y, c.w, &format!("╭{line}╮"), rim);
            g.text(x, y + h - 1, c.w, &format!("╰{line}╯"), rim);
        }
        let pad = if overview { "" } else { " " };
        g.text(
            x + i32::from(c.badge.start),
            y,
            c.badge.len() as u16,
            &format!("{pad}#{}{pad}", index + 1),
            badge_style(c.selected),
        );
        let counted = self.counted_loop(&node.id);
        if let Some((number, region)) = counted {
            let tag = loop_tag(node, number, region, c.tag.len() - 2 * pad.len());
            g.text(
                x + i32::from(c.tag.start),
                y,
                c.tag.len() as u16,
                &format!("{pad}{tag}{pad}"),
                bold(FEEDBACK, bg),
            );
        }
        if overview {
            self.draw_overview(g, y, node, c, label);
            return;
        }
        let kind = kind(node);
        let suffix = node.id != kind && kind.len() + node.id.len() < usize::from(c.w - 4);
        g.text(
            x + 2,
            y + 1,
            c.w - 4,
            &preview(&node.id, c.w - 4),
            bold(INK, bg),
        );
        if suffix {
            g.text(
                x + w - 2 - kind.len() as i32,
                y + 1,
                c.w - 4,
                kind,
                style(MUTED, bg),
            );
        }
        let enlarged = self.zoom.percent() > 100;
        let status = if !matches!(label, "ready" | "placing")
            && let Some(round) = self.live.iteration(&node.id)
        {
            Cow::Owned(format!("{label} · @{round}"))
        } else {
            Cow::Borrowed(label)
        };
        if enlarged {
            g.text(
                x + 2,
                y + 2,
                c.w - 4,
                &status,
                style(state_color(label), bg),
            );
            if let Task::Primitive(p) = &node.task {
                let ty = p.output().name();
                g.text(
                    x + w - 2 - ty.len() as i32,
                    y + 2,
                    5,
                    ty,
                    style(c.accent, bg),
                );
            }
        } else if let Task::Primitive(p) = &node.task
            && (p.is_writer() || (p.inputs().is_empty() && !scene::expandable(&node.task)))
        {
            let offset = if p.is_writer() { 6 } else { 2 };
            g.text(x + offset, y + 2, 8, p.output().name(), style(c.accent, bg));
        }
        let mut footer = y + 3;
        for port in self.sockets(v, node, index) {
            let output = matches!(port.hit, Hit::Output(..));
            let py = y + port.point.1;
            footer = footer.max(py + 1);
            if !graphic {
                g.text(
                    x + port.point.0,
                    py,
                    1,
                    if output { "●" } else { "○" },
                    bold(c.accent, bg),
                );
            }
            let target = format!("{}.{}", node.id, port.name);
            let color = if output {
                c.accent
            } else if counted.is_some_and(|(_, r)| r.feedback.as_ref() == Some(&target)) {
                FEEDBACK
            } else if self.draft.missing.contains(&target) {
                WARNING
            } else {
                MUTED
            };
            // A number still distinguishes arm IDs that truncate to the same prefix.
            let label = if let Hit::Output(_, slot) = port.hit
                && port.name.len() > port.width as usize
            {
                let prefix = format!("{} ", slot + 1);
                Cow::Owned(format!(
                    "{prefix}{}",
                    preview(port.name, port.width - prefix.len() as u16)
                ))
            } else {
                preview(port.name, port.width)
            };
            g.text(x + port.label_x, py, port.width, &label, style(color, bg));
        }
        let desc = if label == "ready" || enlarged {
            card_desc(node)
        } else {
            status
        };
        let first = if enlarged { footer } else { y + h - 2 };
        zoom::draw_preview(
            g,
            x + 2,
            first..y + h - 1,
            c.w - 4,
            &desc,
            style(if enlarged { MUTED } else { state_color(label) }, bg),
        );
    }
}

fn loop_tag(node: &Node, number: usize, region: &Repeat, width: usize) -> String {
    let role = match (node.id == region.start, node.id == region.end) {
        (true, true) => "solo",
        (true, false) => "start",
        (false, true) => "end",
        (false, false) => "body",
    };
    let repeats = region.repeats;
    let tag = format!("L{number} {role} +{repeats}");
    if tag.len() <= width {
        return tag;
    }
    let short = format!("L{number} +{repeats}");
    if short.len() <= width {
        short
    } else {
        format!("+{repeats}")
    }
}

fn card_desc(node: &Node) -> Cow<'_, str> {
    match &node.task {
        Task::Use { name } => Cow::Owned(format!("use {name}")),
        Task::Primitive(p) if p.is_result() && p.destination().is_none() => {
            Cow::Borrowed("Result only")
        }
        Task::Primitive(Primitive::TextInput { value }) if value.is_empty() => {
            Cow::Borrowed("(empty text)")
        }
        Task::Primitive(Primitive::Decision(Decision::If { pointer })) => {
            Cow::Owned(format!("If {pointer}"))
        }
        Task::Primitive(Primitive::Decision(Decision::Model { arms, .. })) => {
            Cow::Owned(format!("{} predicates", arms.len()))
        }
        Task::Primitive(Primitive::Loop { max_iterations, .. }) => {
            Cow::Owned(format!("≤ {max_iterations} iterations"))
        }
        Task::Primitive(Primitive::Join { .. }) => Cow::Borrowed("Join active inputs"),
        Task::Primitive(p) => Cow::Borrowed(p.instruction()),
    }
}

impl Editor {
    fn panel(&mut self, g: &mut Grid, v: View) {
        // Returning to the first row, changing panels or following live
        // output invalidates offsets. Only settled detail views reuse them.
        if self.scroll == 0
            || !matches!(
                self.mode,
                Mode::Binding(_) | Mode::Inspect | Mode::Proposal(_) | Mode::Review(_)
            )
            || self.live.running()
        {
            self.pages = Pages::default();
        }
        let title = match &self.mode {
            Mode::Recheck(_) => {
                let (left, width) = v.recheck_button();
                center(g, 0, 0, v.cols, "Size changed", bold(WARNING, BG));
                let st = bold(ACCENT, CARD);
                g.fill(left, 2, width, 2, st);
                center(g, left, 2, width, "a  Review again", st);
                center(g, 0, 4, v.cols, "Decision paused", style(INK, BG));
                return;
            }
            Mode::Menu(m) if m.kind == MenuKind::Confirm => {
                v.draw_confirmation(self, g, m);
                return;
            }
            Mode::Menu(m) if m.title.width() > usize::from(v.cols - 2) => {
                m.short_title.as_deref().unwrap_or(&m.title)
            }
            Mode::Menu(m) => m.title.as_str(),
            Mode::Secret(_) => "OpenAI key · hidden",
            Mode::Edit(f, _) => f.title(self),
            Mode::Inspect => "Node details",
            Mode::Binding(_) => "Saved input",
            Mode::Proposal(panel) => panel.title(),
            Mode::Review(review) => review.title,
            Mode::Help(guide) => guide.title(),
            _ => return,
        };
        g.fill(0, 0, v.cols, 1, style(INK, PANEL));
        let mut title_width = v.cols - 2;
        let mut title_x = 1;
        // The whole target lands on passive cells of the restored field.
        // Footer Back would put a repeated press on Cancel or Apply.
        if matches!(&self.mode, Mode::Menu(m) if m.instruction.is_some()) {
            let st = bold(INK, BUTTON);
            g.fill(0, 0, VARIABLES_BACK, 2, st);
            center(g, 0, 0, VARIABLES_BACK, "Back", st);
            title_x += i32::from(VARIABLES_BACK);
            title_width = v.cols - VARIABLES_BACK - 1;
        }
        if let Some((width, label, _)) = v.panel_button(self) {
            title_width -= width;
            let st = bold(INK, BUTTON);
            let left = i32::from(v.cols - width);
            g.fill(left, 0, width, 1, st);
            center(g, left, 0, width, label, st);
        }
        if let Some((left, width)) = v.edit_stop(self) {
            title_width -= width;
            let st = bold(BG, ACCENT);
            g.fill(left, 0, width, 1, st);
            center(g, left, 0, width, "Stop", st);
        }
        g.text(
            title_x,
            0,
            title_width,
            &preview(title, title_width),
            bold(ACCENT, PANEL),
        );
        match &self.mode {
            Mode::Menu(m) => {
                let start = m.focus / v.page() * v.page();
                let x = v.menu_left();
                let w = v.cols.min(56);
                if m.kind == MenuKind::Activity && m.items.is_empty() {
                    for (i, line) in ["Check the listener", "terminal for skips", "or refusals."]
                        .into_iter()
                        .enumerate()
                    {
                        g.text(x + 1, 2 + i as i32, w - 2, line, style(MUTED, BG));
                    }
                }
                for (i, (key, name, action)) in
                    m.items.iter().enumerate().skip(start).take(v.page())
                {
                    let y = 2 + 2 * (i - start) as i32;
                    let focus = m.focus == i;
                    let bg = if focus {
                        ACTIVE
                    } else if i % 2 == 0 {
                        CARD
                    } else {
                        PANEL
                    };
                    g.fill(x, y, w, 2, style(INK, bg));
                    let label = bold(if focus { ACCENT } else { INK }, bg);
                    let key_style = if focus {
                        bold(BG, ACCENT)
                    } else {
                        bold(ACCENT, bg)
                    };
                    if let Action::OpenActivity(row) = action {
                        let status = row.status.label();
                        let id = &row.run_id;
                        let size = usize::from(w - 2).saturating_sub(status.len() + 1);
                        let detail = if size >= id.len() {
                            format!("{status} {id}")
                        } else if size >= 5 {
                            format!("{status} …{}", &id[id.len() + 1 - size..])
                        } else {
                            status.to_string()
                        };
                        g.text(x + 1, y, w - 2, &preview(name, w - 2), label);
                        g.text(x + 1, y + 1, w - 2, &detail, style(INK, bg));
                        continue;
                    }
                    if let Action::StartWith(starter) = action {
                        g.text(x + 1, y, 1, &key.to_string(), key_style);
                        g.text(x + 4, y, w - 5, name, label);
                        g.text(
                            x + 4,
                            y + 1,
                            w - 5,
                            starter.description(w - 5),
                            style(INK, bg),
                        );
                        continue;
                    }
                    if let Action::Proposals(proposals::Command::Open(row)) = action {
                        let state = if row.approved() { "Allowed" } else { "Pending" };
                        let detail = format!("{state}  {}", row.summary);
                        g.text(x + 1, y, w - 2, name, label);
                        g.text(x + 1, y + 1, w - 2, &detail, style(INK, bg));
                        continue;
                    }
                    let mark = match action {
                        Action::Include(_, true) => '✓',
                        Action::Include(_, false) => '○',
                        _ => *key,
                    };
                    if let Action::Triggers(triggers::Command::Connect(_, Some(index))) = action {
                        // This is the stable card number in the Flow list.
                        g.text(x, y, 4, &format!("{:>3}", index + 1), key_style);
                    } else if matches!(action, Action::InspectCause(_) | Action::InspectInput(_)) {
                        // Even the parts of two package paths that fit here
                        // can be identical. Give each a stable position.
                        g.text(x, y, 4, &format!("{:>3}", i + 1), key_style);
                    } else {
                        g.text(x + 1, y, 1, &mark.to_string(), key_style);
                    }
                    let available = if let Action::Select(index) = action {
                        g.text(x, y, 4, &format!("{:>3}", index + 1), key_style);
                        let status = self.live.label(name);
                        g.text(
                            x + i32::from(w) - 11,
                            y,
                            10,
                            status,
                            style(state_color(status), bg),
                        );
                        w - 16
                    } else {
                        w - 5
                    };
                    // Use the second half of the tap target for long names.
                    // Keep the suffix where similar IDs and ports often differ.
                    // For a long immediate-copy label, show the entire
                    // destination before spending space on an origin.
                    let short;
                    let display = if matches!(action, Action::CopyBlock(_))
                        && name.width() > usize::from(available) * 2
                    {
                        name.split_once(" ← ").map_or(name.as_str(), |(key, _)| key)
                    } else if matches!(action, Action::Triggers(triggers::Command::Edit(_)))
                        && name.width() > 2 * usize::from(available)
                    {
                        name.split_once(" · ").map_or(name.as_str(), |(id, _)| id)
                    } else if matches!(action, Action::InspectInput(_))
                        && let Some((key, status)) = name.split_once(" · ")
                        && key.len() > usize::from(available)
                    {
                        // Port and occurrence IDs are ASCII. Even narrow
                        // lists must distinguish successive loop rounds.
                        let prefix = key
                            .split('/')
                            .find(|s| s.starts_with('@'))
                            .map(|s| s.split('.').next().unwrap())
                            .unwrap_or(&key[..6]);
                        let tail = usize::from(available) - prefix.len() - 1;
                        short = format!("{prefix}…{} · {status}", &key[key.len() - tail..]);
                        &short
                    } else {
                        name.as_str()
                    };
                    let (first, rest) = split_label(display, available);
                    g.text(x + 4, y, available, first, label);
                    let width = w - 5;
                    if rest.width() <= usize::from(width) {
                        g.text(x + 4, y + 1, width, rest, label);
                    } else {
                        let mut remaining = usize::from(width - 1);
                        let mut cut = rest.len();
                        for (i, g) in rest.grapheme_indices(true).rev() {
                            let Some(space) = remaining.checked_sub(g.width()) else {
                                break;
                            };
                            remaining = space;
                            cut = i;
                        }
                        g.text(x + 4, y + 1, width, &format!("…{}", &rest[cut..]), label);
                    }
                }
            }
            Mode::Secret(entry) => {
                g.fill(1, 1, v.cols - 2, 3, style(INK, CARD));
                g.text(2, 2, v.field_width(), entry.mask(), bold(ACCENT, CARD));
                g.text(2, 4, v.field_width(), "OS store only", style(INK, BG));
            }
            Mode::Edit(_, input) => {
                let h = v.rows - 6;
                let (rows, x, y) = input.rows(v.field_width(), h);
                g.fill(1, 1, v.cols - 2, h + 2, style(INK, CARD));
                for (i, row) in rows.iter().enumerate() {
                    g.text(2, i as i32 + 2, v.field_width(), row, style(INK, CARD));
                }
                let cell = rows
                    .get(y as usize)
                    .and_then(|line| {
                        let mut col = 0;
                        line.graphemes(true).find(|s| {
                            let here = col == usize::from(x);
                            col += s.width().max(1);
                            here
                        })
                    })
                    .unwrap_or(" ");
                g.text(
                    i32::from(x) + 2,
                    i32::from(y) + 2,
                    2,
                    cell,
                    bold(BG, ACCENT),
                );
            }
            Mode::Proposal(panel) => {
                self.pages.literal = true;
                self.scroll = self.pages.draw(
                    g,
                    v.reading_area(),
                    BG,
                    self.scroll,
                    &[(INK, panel.body().into())],
                );
            }
            Mode::Review(review) => {
                self.pages.literal = review.literal;
                self.scroll = self.pages.draw(
                    g,
                    v.reading_area(),
                    BG,
                    self.scroll,
                    &[(INK, review.body.as_str().into())],
                );
            }
            Mode::Help(guide) => {
                let blocks: Vec<_> = guide
                    .blocks()
                    .iter()
                    .map(|&(color, text)| (color, text.into()))
                    .collect();
                self.scroll =
                    paragraphs(g, (2, 2, v.cols - 4, v.rows - 5), BG, self.scroll, &blocks);
            }
            Mode::Binding(panel) => {
                let blocks = [
                    (DETAIL, panel.heading.as_str().into()),
                    (INK, panel.escaped.as_str().into()),
                    (MUTED, panel.detail.as_str().into()),
                ];
                self.scroll = self
                    .pages
                    .draw(g, v.reading_area(), BG, self.scroll, &blocks);
            }
            Mode::Inspect => {
                let mut pages = std::mem::take(&mut self.pages);
                self.scroll = self.details(g, v.reading_area(), BG, self.scroll, &mut pages);
                if !self.live.running() {
                    self.pages = pages;
                }
            }
            _ => (),
        }
    }

    fn details(
        &self,
        g: &mut Grid,
        area: (i32, i32, u16, u16),
        bg: u32,
        scroll: usize,
        pages: &mut Pages,
    ) -> usize {
        let Ok(n) = self.selected() else {
            return paragraphs(
                g,
                area,
                bg,
                0,
                &[(
                    MUTED,
                    "Select a card to see its inputs, results and logs.".into(),
                )],
            );
        };
        let separator = if area.2 < 24 { " / " } else { "   /   " };
        let mut blocks: Vec<(u32, Cow<'_, str>)> =
            vec![(ACCENT, format!("{}{separator}{}", n.id, kind(n)).into())];
        let counted = self.counted_loop(&n.id);
        let state = self.live.label(&n.id);
        let steps = self.inspected_steps(&n.id);
        let mut loop_info = Vec::new();
        if let Some((number, region)) = counted {
            let repeats = region.repeats;
            loop_info.push((
                DETAIL,
                format!("L{number} +{repeats} · {} total", repeats + 1).into(),
            ));
            loop_info.push((INK, format!("{} → {}", region.start, region.end).into()));
            if let Some(port) = &region.feedback {
                loop_info.push((DETAIL, format!("{}.out → {port}", region.end).into()));
            } else {
                loop_info.push((MUTED, "No feedback".into()));
            }
        }
        if area.3 > 7 || steps.is_empty() {
            blocks.append(&mut loop_info);
        }
        if self.cause.is_none()
            && steps
                .first()
                .is_none_or(|(_, rec)| rec.state.label() != state)
        {
            blocks.push((state_color(state), state.into()));
        }
        for (i, (id, rec)) in steps.into_iter().enumerate() {
            if i == 1 {
                blocks.push((MUTED, "\nOTHER STEPS".into()));
            }
            let label = rec.state.label();
            let short = i == 0 && area.3 <= 7 && !self.live.running();
            // Leave a row for actual data even with a two-line card heading.
            let inline = short && id == n.id && label == "succeeded" && rec.attempt > 0;
            let heading = if inline {
                Cow::Owned(format!("{label} Attempt {}", rec.attempt))
            } else if id == n.id {
                Cow::Borrowed(label)
            } else {
                Cow::Owned(format!("{id} · {label}"))
            };
            blocks.push((state_color(label), heading));
            if let Some(undo) = self.live.rollback.get(id) {
                blocks.push((
                    FEEDBACK,
                    format!(
                        "ROLLBACK · {} · attempt {}",
                        undo.state.label(),
                        undo.attempt
                    )
                    .into(),
                ));
                if let Some(err) = undo.state.error() {
                    blocks.push((ERROR, err.into()));
                }
                if let Some(output) = undo.state.output() {
                    blocks.push((INK, output.into()));
                }
                if !undo.stderr.is_empty() {
                    blocks.push((WARNING, undo.stderr.as_str().into()));
                }
                if undo.state.label() == "running" {
                    for stream in [Stream::Stdout, Stream::Stderr] {
                        let text = self.live.preview(&format!("rollback:{id}"), stream);
                        if !text.is_empty() {
                            blocks.push((INK, text.into()));
                        }
                    }
                }
                blocks.push((MUTED, "FORWARD".into()));
            } else if self.live.uncompensated.iter().any(|s| s == id) {
                blocks.push((WARNING, "No rollback command".into()));
            }
            if let Some(detail) = rec.routing_summary() {
                blocks.push((DETAIL, detail.into()));
            }
            // Put the saved process diagnostic before the adapter's
            // generic exit message when only five body rows are available.
            let diagnostic_first = short && label == "failed" && !rec.stderr.is_empty();
            if diagnostic_first {
                blocks.push((WARNING, rec.stderr.as_str().into()));
            }
            if let Some(err) = rec.state.error() {
                blocks.push((ERROR, err.into()));
            }
            if short && label == "blocked" && id == n.id && counted.is_none() {
                for port in self.graph().inputs(&n.task).unwrap().keys() {
                    let end = format!("{}.{port}", n.id);
                    if let Some(edge) = self.graph().edges.iter().find(|edge| edge.to == end) {
                        blocks.push((DETAIL, format!("{port} ← {}", edge.from).into()));
                    }
                }
            }
            if rec.attempt > 0 && !inline {
                blocks.push((MUTED, format!("Attempt {}", rec.attempt).into()));
            }
            if let Some(value) = rec.state.value() {
                let output = value.display();
                let heading = if self.live.event_input.as_deref() == Some(id) {
                    "Saved event · c copy".to_owned()
                } else if short {
                    format!("OUTPUT · {} ms", rec.elapsed_ms)
                } else {
                    format!("\nOUTPUT  ·  {} ms", rec.elapsed_ms)
                };
                blocks.push((ACCENT, heading.into()));
                blocks.push((
                    INK,
                    if output.is_empty() {
                        "(empty)".into()
                    } else {
                        output
                    },
                ));
            } else if rec.state.label() == "running" {
                let output = self.live.preview(id, Stream::Stdout);
                if !output.is_empty() {
                    blocks.extend([(ACCENT, "\nLIVE OUTPUT".into()), (INK, output.into())]);
                }
            }
            let error = if rec.state.label() == "running" {
                self.live.preview(id, Stream::Stderr).into()
            } else {
                Cow::Borrowed(rec.stderr.as_str())
            };
            if !diagnostic_first && !error.is_empty() {
                blocks.extend([(WARNING, "\nDIAGNOSTICS".into()), (INK, error)]);
            }
            if i == 0 {
                blocks.append(&mut loop_info);
            }
        }
        if !self.live.run_id.is_empty() {
            blocks.push((DETAIL, format!("\nRun {}", self.live.run_id).into()));
            if !self.live.running() {
                blocks.push((MUTED, format!("Revision {}", self.live.revision).into()));
            }
        }
        blocks.push((
            MUTED,
            match self.graph().on_failure {
                weave::model::OnFailure::Keep => "On failure · keep results",
                weave::model::OnFailure::Rollback => "On failure · automatic rollback",
            }
            .into(),
        ));
        blocks.push((
            MUTED,
            if self.live.bindings.is_empty() {
                "\nINPUTS".into()
            } else {
                "\nINPUT WIRING".into()
            },
        ));
        let inputs = self.graph().inputs(&n.task).unwrap();
        if inputs.is_empty() {
            blocks.push((INK, "None".into()));
        }
        for (port, ty) in inputs {
            let end = format!("{}.{port}", n.id);
            let source = self.graph().edges.iter().find(|e| e.to == end);
            let feedback = counted.filter(|(_, r)| r.feedback.as_ref() == Some(&end));
            if let Some((_, region)) = feedback {
                let initial = if *ty == DataType::Json {
                    "{}"
                } else {
                    "empty text"
                };
                blocks.push((
                    DETAIL,
                    format!("{port} ← previous {}.out ({ty:?})", region.end).into(),
                ));
                blocks.push((MUTED, format!("First pass · {initial}").into()));
            } else {
                let value = source.map_or("unconnected", |e| e.from.as_str());
                blocks.push((INK, format!("{port} ← {value} ({ty:?})").into()));
            }
            if matches!(&n.task, Task::Primitive(p) if p.is_process())
                && (source.is_some() || feedback.is_some())
            {
                blocks.push((DETAIL, Primitive::reference(port).into()));
            }
        }
        for name in self.graph().output_names(&n.task) {
            blocks.push((
                MUTED,
                format!("\nPORT · {name} ({:?})", self.draft.outputs[&n.id]).into(),
            ));
            let from = format!("{}.{name}", n.id);
            for edge in self.graph().edges.iter().filter(|e| e.from == from) {
                blocks.push((INK, format!("→ {}", edge.to).into()));
            }
            if let Some((_, region)) = counted
                && region.end == n.id
                && let Some(to) = &region.feedback
            {
                blocks.push((DETAIL, format!("→ {to} · next pass").into()));
            }
        }
        if let Some(max) = n.max_steps {
            blocks.push((DETAIL, format!("Max steps · {max}").into()));
        }
        self.instructions(
            &mut blocks,
            &n.task,
            self.live.event_input.as_ref() == Some(&n.id),
        );
        pages.draw(g, area, bg, scroll, &blocks)
    }

    fn instructions<'a>(
        &'a self,
        blocks: &mut Vec<(u32, Cow<'a, str>)>,
        task: &'a Task,
        manual_sample: bool,
    ) {
        let p = match task {
            Task::Primitive(p) => p,
            Task::Use { name } => match &self.graph().definitions[name] {
                Definition::Preset(p) => p,
                Definition::Graph(pkg) => {
                    blocks.push((DETAIL, format!("\nPACKAGE · {name}").into()));
                    for child in &pkg.nodes {
                        blocks.push((ACCENT, format!("\n{} / {}", child.id, kind(child)).into()));
                        self.instructions(blocks, &child.task, false);
                    }
                    for edge in &pkg.edges {
                        blocks.push((MUTED, format!("{} → {}", edge.from, edge.to).into()));
                    }
                    blocks.push((DETAIL, format!("Returns {}", pkg.output).into()));
                    return;
                }
            },
        };
        match p {
            Primitive::Decision(Decision::If { pointer }) => {
                let test = if pointer.is_empty() { "root" } else { pointer };
                blocks.push((MUTED, format!("\nIF · JSON boolean at {test}").into()));
                return;
            }
            Primitive::Decision(Decision::Model {
                arms,
                top_k,
                fallback,
                ..
            }) => {
                let count = top_k.map_or_else(|| "all".into(), |k| k.to_string());
                blocks.push((
                    MUTED,
                    format!("\nDECISION · top {count} · {}", edit::timeout_label(p)).into(),
                ));
                for arm in arms {
                    blocks.push((
                        DETAIL,
                        format!("{} · {} ≥ {}", arm.id, arm.name, arm.threshold).into(),
                    ));
                    blocks.push((INK, arm.description.as_str().into()));
                }
                if let Some(name) = fallback {
                    blocks.push((MUTED, format!("Fallback · {name}").into()));
                }
                return;
            }
            Primitive::Loop { max_iterations, .. } => {
                blocks.push((
                    MUTED,
                    format!("\nLOOP · max {max_iterations} iterations").into(),
                ));
                return;
            }
            Primitive::Join { .. } => {
                blocks.push((MUTED, "\nJOIN · active inputs as JSON".into()));
                return;
            }
            _ => (),
        }
        let heading = match p {
            Primitive::Shell(_) => "\nCOMMAND",
            Primitive::TextInput { .. } => "\nLITERAL TEXT",
            Primitive::JsonInput { .. } if manual_sample => "\nManual sample",
            Primitive::JsonInput { .. } => "\nJSON OBJECT",
            Primitive::FileInput(_) => "\nREAD FILE",
            _ if p.is_writer() && p.destination().is_some() => "\nWRITE FILE",
            _ if p.is_result() => "\nRESULT ONLY",
            _ => "\nPROMPT",
        };
        blocks.push((MUTED, heading.into()));
        if !p.instruction().is_empty() {
            blocks.push((INK, p.instruction().into()));
        }
        let contract = match p {
            Primitive::Shell(s) if s.template => "stdin · selected streams",
            Primitive::Shell(s) if s.inputs.len() > 1 => "stdin · named JSON object",
            Primitive::Shell(s) if s.inputs.is_empty() => "stdin · empty",
            Primitive::Shell(_) => "stdin · raw output",
            Primitive::TextInput { .. } | Primitive::JsonInput { .. } => {
                let len = p.instruction().len();
                let detail = if manual_sample {
                    format!("Manual sample · {len} B")
                } else {
                    format!("{len} bytes · literal")
                };
                blocks.push((DETAIL, detail.into()));
                return;
            }
            Primitive::FileInput(_) => p.output().name(),
            _ if p.is_writer() && p.overwrite() => "Overwrite · on",
            _ if p.destination().is_some() => "Overwrite · off",
            _ if p.is_result() => "Forward in to out",
            _ if p.is_template() => "Prompt · inline variables",
            _ if p.inputs().is_empty() => "Prompt only",
            _ => "Prompt + named JSON object",
        };
        blocks.push((DETAIL, contract.into()));
        if let Some(command) = p.compensate() {
            blocks.push((FEEDBACK, "\nROLLBACK COMMAND".into()));
            blocks.push((INK, command.into()));
        }
        if let Some(example) = p.agent().and_then(|a| a.output_example.as_ref()) {
            blocks.push((MUTED, "\nJSON EXAMPLE".into()));
            blocks.push((INK, example.as_str().into()));
        }
        if let Some(model) = p.model() {
            blocks.push((MUTED, format!("Model · {model}").into()));
        }
        if let Primitive::Codex(agent) = p
            && p.supports_service_tier()
        {
            let label = agent.service_tier.map_or("default", |tier| tier.label());
            blocks.push((MUTED, format!("Service tier · {label}").into()));
        }
        if p.agent().is_some() {
            blocks.push((
                MUTED,
                format!("Reasoning effort · {}", p.effort().unwrap_or("default")).into(),
            ));
        }
        blocks.push((MUTED, format!("\n{}", edit::timeout_label(p)).into()));
    }
}

// Prefer a space when a word would straddle a row. Long names, paths and
// command text still wrap at grapheme boundaries. Keep all bytes in order.
fn paragraph_row(line: &str, width: u16) -> (&str, &str) {
    let w = usize::from(width);
    // ASCII log lines are common. Include two characters of lookahead
    // to avoid splitting a combining cluster at the word break.
    if line.as_bytes()[..line.len().min(w + 2)].is_ascii() {
        if line.len() <= w {
            return (line, "");
        }
        if line.as_bytes()[w] == b' ' {
            return line.split_at(w + 1);
        }
        let split = line[..w]
            .rfind(' ')
            .filter(|&i| line.as_bytes()[..i].iter().any(|&c| c != b' '))
            .map_or(w, |i| i + 1);
        return line.split_at(split);
    }
    let mut left = w;
    let mut space = 0;
    let mut word = false;
    for (i, g) in line.grapheme_indices(true) {
        let Some(rest) = left.checked_sub(g.width().max(1)) else {
            if g == " " {
                return line.split_at(i + 1);
            }
            return line.split_at(if space > 0 { space } else { i });
        };
        left = rest;
        if g != " " {
            word = true;
        } else if word {
            space = i + 1;
        }
    }
    (line, "")
}

#[test]
fn wrap_narrow_reviews_without_splitting_words_or_clusters() {
    let line = "May repeat effects. Uses saved results.";
    assert_eq!(
        paragraph_row(line, 34),
        ("May repeat effects. Uses saved ", "results.")
    );
    assert_eq!(paragraph_row("from review", 4), ("from ", "review"));
    assert_eq!(paragraph_row("  longname", 6), ("  long", "name"));
    assert_eq!(paragraph_row("界e\u{301}界", 3), ("界e\u{301}", "界"));
}

#[test]
fn counted_cards_share_their_labels_and_feedback_route_in_text_and_kitty() {
    let graph = weave::document::parse(br#"{
        "version":1,
        "nodes":[
            {"id":"draft","task":{"kind":"shell","command":"cat","inputs":{"base":"text","review":"text"}}},
            {"id":"check","task":{"kind":"shell","command":"cat","inputs":{"in":"text"}}},
            {"id":"edit","task":{"kind":"shell","command":"cat","inputs":{"in":"text"}}},
            {"id":"solo","task":{"kind":"shell","command":"true"}}
        ],
        "edges":[{"from":"draft.out","to":"check.in"},{"from":"check.out","to":"edit.in"}],
        "loops":[
            {"start":"draft","end":"edit","repeats":2,"feedback":"draft.review"},
            {"start":"solo","end":"solo","repeats":0}
        ]
    }"#).unwrap();
    let mut e = Editor::load(Document::create(Path::new("unused.json"), graph), 1).unwrap();
    let (scene, nodes) = e.scene(View::new(Size {
        cols: 80,
        rows: 24,
        pixel_width: 0,
        pixel_height: 0,
    }));
    let card = |id| &scene.cards[nodes.iter().position(|n| n.id == id).unwrap()];
    assert_eq!(scene.wires.len(), 3);
    let feedback = &scene.wires[2];
    assert_eq!(feedback.color, FEEDBACK);
    assert_eq!(feedback.points[0], card("edit").ports[0]);
    assert_eq!(feedback.points.last(), Some(&card("draft").ports[2]));

    let render = |editor: &mut Editor, cols, rows| {
        let size = Size {
            cols,
            rows,
            pixel_width: cols * 8,
            pixel_height: rows * 16,
        };
        let mut pixels = Vec::new();
        editor.focus(View::new(size));
        let grid = editor.draw(View::new(size), size, &mut Pixels::default(), &mut pixels);
        let mut out = Vec::new();
        grid.write(None, &mut out);
        String::from_utf8(out).unwrap()
    };
    for renderer in [Renderer::TextOnly, Renderer::Kitty] {
        e.renderer = renderer;
        for (index, tag) in ["L1 start +2", "L1 body +2", "L1 end +2", "L2 solo +0"]
            .iter()
            .enumerate()
        {
            e.selected = index;
            let phone = render(&mut e, 22, 9);
            assert!(phone.contains(if renderer == Renderer::Kitty {
                "KITTY"
            } else {
                "TEXT"
            }));
            assert!(phone.contains(tag));
            assert!(phone.contains(&format!("#{}", index + 1)));
        }
    }
    e.selected = 0;
    e.mode = Mode::Inspect;
    let detail = render(&mut e, 60, 30);
    assert!(detail.contains("L1 +2 · 3 total"));
    assert!(detail.contains("edit.out → draft.review"));
    assert!(detail.contains("review ← previous edit.out"));
    assert!(detail.contains("First pass · empty text"));
    assert!(detail.contains("{{review.out}}"));
    e.mode = Mode::Edit(
        Field::Repeats(loops::Count::Change(0)),
        Input::new("255".into()),
    );
    assert!(render(&mut e, 22, 9).contains("256 total"));
}

fn paragraphs(
    g: &mut Grid,
    (x, y, w, h): (i32, i32, u16, u16),
    bg: u32,
    scroll: usize,
    blocks: &[(u32, Cow<'_, str>)],
) -> usize {
    Pages::default().draw(g, (x, y, w, h), bg, scroll, blocks)
}
