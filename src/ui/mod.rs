//! The editor operates on the same document that the CLI reads. A preview
//! (gesture, field, camera, menu or run) never mutates the saved graph.
mod bindings;
mod browser;
mod clipboard;
mod compare;
mod control;
mod credential;
mod edit;
mod grid;
mod help;
mod input;
mod live;
mod loops;
mod proposals;
mod repeat;
mod routes;
mod runs;
mod scene;
mod starters;
mod triggers;
mod view;
mod viewport;
use viewport::{Zoom, camera};

use std::{
    collections::VecDeque,
    io::{self, Write},
    path::Path,
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use self::{
    edit::{Action, Field, Menu, MenuKind, Parent},
    grid::Grid,
    help::Guide,
    input::Input,
    live::Live,
    scene::{Hit, View, WireId},
};
use anyhow::{Result, ensure};
use weave::{
    document::Document,
    layout::{self, CARD_WIDTH, card_height},
    model::{Node, Position, Task, WORLD_LIMIT, Workflow},
    pixels::Pixels,
    plan::Draft,
    terminal::{Event, Key, Mouse, Size, Terminal},
};

type Point = (i32, i32);

fn pos(x: i32, y: i32) -> Position {
    Position {
        x: x.clamp(-WORLD_LIMIT, WORLD_LIMIT),
        y: y.clamp(-WORLD_LIMIT, WORLD_LIMIT),
    }
}

#[derive(Default)]
enum Mode {
    #[default]
    Canvas,
    Pan,
    Place {
        node: Node,
        moving: bool,
    },
    Wire {
        from: Hit,
        tip: Option<Point>,
    },
    Menu(Menu),
    Secret(crate::key::Entry),
    Edit(Field, Input),
    Inspect,
    Binding(bindings::Panel),
    Help(Guide),
    Review(runs::Review),
    Recheck(Box<Mode>),
    Proposal(Box<proposals::Panel>),
}

impl Mode {
    // A worker can join while Quit is open, even behind a resize pause.
    // Keep the same choices and focus. A completed job cannot be stopped.
    fn run_ended(&mut self, dirty: bool) {
        match self {
            Self::Recheck(previous) => previous.run_ended(dirty),
            Self::Menu(menu) if menu.kind == MenuKind::Confirm => {
                if let Some((_, name, Action::Discard)) = menu.items.last_mut() {
                    if dirty {
                        menu.title = "Save changes?".into();
                    } else {
                        menu.title = "Run ended · Quit?".into();
                        *name = "Quit".into();
                    }
                }
            }
            _ => (),
        }
    }

    fn resumed(self) -> Self {
        match self {
            Self::Recheck(previous) => *previous,
            previous => previous,
        }
    }
}

enum Grab {
    Button(Action),
    Card {
        index: usize,
        offset: Point,
        preview: Option<Position>,
    },
    Pan {
        at: Point,
        camera: Position,
    },
    Wire,
    Place {
        on_canvas: bool,
    },
    Target(Hit),
    Overview(usize),
    Mobile {
        at: Point,
        index: Option<usize>,
    },
}

#[derive(Clone)]
struct Snapshot {
    bytes: Rc<Vec<u8>>,
    selected: usize,
    // Only snapshots from before a Combine need their own base. Never
    // interpret an older graph as deleting changes from the new disk file.
    prior: Option<Rc<Vec<u8>>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Renderer {
    TextOnly,
    Text,
    Kitty,
}

struct Editor {
    doc: Document,
    draft: Draft,
    selected: usize,
    selected_wire: Option<WireId>,
    sidebar: bool,
    camera: Position,
    zoom: Zoom,
    phone: bool,
    mobile_first: usize,
    renderer: Renderer,
    grab: Option<Grab>,
    repeat: repeat::LastInput,
    mode: Mode,
    undo: VecDeque<Snapshot>,
    redo: VecDeque<Snapshot>,
    current: Rc<Vec<u8>>,
    saved: Rc<Vec<u8>>,
    prior: Option<Rc<Vec<u8>>>,
    quit: bool,
    message: String,
    error: bool,
    file_conflict: bool,
    scroll: usize,
    pages: view::Pages,
    // Source card and the exact occurrence selected via Cause. The
    // primary record of its enclosing package may be a different failure.
    cause: Option<(usize, String)>,
    live: Live,
    jobs: usize,
}

impl Editor {
    fn open(path: &Path, jobs: usize) -> Result<Self> {
        let doc = if path.try_exists()? {
            Document::open(path)?
        } else {
            Document::create(path, Workflow::default())
        };
        Self::load(doc, jobs)
    }

    fn load(mut doc: Document, jobs: usize) -> Result<Self> {
        let draft = doc.workflow.draft()?;
        layout::place_missing(&mut doc.workflow);
        let current = Rc::new(weave::document::encode(&doc.workflow)?);
        Ok(Self {
            doc,
            draft,
            jobs,
            selected: 0,
            selected_wire: None,
            sidebar: true,
            camera: Position::default(),
            zoom: Zoom::default(),
            phone: false,
            mobile_first: 0,
            renderer: Renderer::TextOnly,
            grab: None,
            repeat: repeat::LastInput::default(),
            mode: Mode::Canvas,
            undo: VecDeque::new(),
            redo: VecDeque::new(),
            saved: current.clone(),
            prior: None,
            current,
            quit: false,
            message: String::new(),
            error: false,
            file_conflict: false,
            scroll: 0,
            pages: view::Pages::default(),
            cause: None,
            live: Live::default(),
        })
    }

    fn dirty(&self) -> bool {
        self.prior.is_some() || self.current != self.saved
    }

    fn graph(&self) -> &Workflow {
        &self.doc.workflow
    }

    fn selected(&self) -> Result<&Node> {
        self.graph()
            .nodes
            .get(self.selected)
            .ok_or_else(|| anyhow::anyhow!("Add a node first"))
    }

    fn notice(&mut self, message: impl Into<String>) {
        self.message = message.into();
        self.error = false;
        self.file_conflict = false;
    }

    fn pick(&mut self, index: usize, view: View) {
        self.cause = None;
        self.selected_wire = None;
        self.selected = index;
        self.scroll = 0;
        if let Ok(n) = self.selected() {
            self.reveal(view, n.position.unwrap(), card_height(self.graph(), n));
        }
    }

    fn escape(&mut self) {
        self.cause = None;
        self.selected_wire = None;
        self.grab = None;
        self.mode = Mode::Canvas;
        self.scroll = 0;
        self.notice("");
    }

    fn cancel(&mut self, view: View) {
        let previous = std::mem::take(&mut self.mode).resumed();
        let cause = self.cause.take();
        self.escape();
        match previous {
            Mode::Proposal(panel) => panel.back(self),
            Mode::Binding(panel) => {
                self.cause = cause;
                self.menu(panel.menu);
            }
            Mode::Place { .. } => self.pick(self.selected, view),
            Mode::Inspect if cause.is_some() => {
                self.pick(cause.unwrap().0, view);
                self.mode = Mode::Inspect;
            }
            Mode::Menu(Menu {
                instruction: Some(input),
                ..
            }) => {
                self.mode = Mode::Edit(Field::Instruction, input);
            }
            previous => {
                let parent = match previous {
                    Mode::Menu(m) => m.parent,
                    Mode::Review(r) => r.back,
                    Mode::Edit(Field::Trigger(setting), _) => setting.parent(),
                    _ => Parent::Canvas,
                };
                match parent {
                    Parent::Canvas => (),
                    Parent::Inspector => {
                        self.cause = cause;
                        self.mode = Mode::Inspect;
                    }
                    Parent::Trigger(i) => self.menu(self.trigger_menu(i)),
                    Parent::TriggerList(row) => self.menu(self.trigger_list(row)),
                    Parent::Schedule => self.menu(triggers::schedules(2)),
                }
            }
        }
    }

    // A new viewport can move a destructive action under the last tap.
    // Keep the exact review, but require a separate, disjoint action to
    // display the decision buttons again. Never fall through to the canvas.
    fn resized(&mut self, view: View) {
        self.grab = None;
        self.repeat.resized();
        match &mut self.mode {
            Mode::Proposal(p) if p.operation().is_some() => {
                self.cancel(view);
                self.notice("Resized · ask again");
            }
            Mode::Wire { tip, .. } => *tip = None,
            Mode::Menu(m) if m.kind == MenuKind::Confirm => {
                m.focus = 0;
                self.mode = Mode::Recheck(Box::new(std::mem::take(&mut self.mode)));
            }
            Mode::Review(r) if r.decision.is_some() => {
                self.mode = Mode::Recheck(Box::new(std::mem::take(&mut self.mode)));
            }
            _ => (),
        }
        self.fit(view);
        if let Mode::Place { node, .. } = &self.mode {
            self.reveal(
                view,
                node.position.unwrap(),
                card_height(self.graph(), node),
            );
        }
    }

    fn event(&mut self, event: Event, view: View) -> Result<()> {
        if !view.usable() {
            if matches!(event, Event::Key(Key::Ctrl('c'))) && self.live.running() {
                self.live.stop();
            }
            if matches!(event, Event::Key(Key::Char('q')))
                && matches!(self.mode, Mode::Canvas)
                && !self.dirty()
                && !self.live.running()
            {
                self.quit = true;
            }
            return Ok(());
        }
        if let Some(hint) = self.repeat.blocked(&event) {
            self.grab = None;
            self.notice(hint);
            return Ok(());
        }
        if let Event::Mouse(button, x, y) = event {
            return self.mouse(button, (x.into(), y.into()), view);
        }
        // A paste can replace the destination under a held Apply button.
        self.grab = None;
        if matches!(event, Event::PasteTooLarge) {
            anyhow::bail!("Paste over 4 MiB");
        }
        if let Event::Paste(text) = event {
            match &mut self.mode {
                Mode::Edit(
                    Field::Text | Field::FilePath | Field::ResultPath | Field::Workflow(_),
                    input,
                ) => input.insert(&text),
                Mode::Edit(_, input) => input.paste(&text),
                Mode::Secret(entry) => entry.paste(text)?,
                _ => (),
            }
            return Ok(());
        }
        let Event::Key(key) = event else {
            return Ok(());
        };
        match key {
            Key::Esc => {
                self.cancel(view);
                return Ok(());
            }
            Key::Ctrl('o')
                if matches!(
                    self.mode,
                    Mode::Canvas | Mode::Inspect | Mode::Binding(_) | Mode::Edit(..)
                ) =>
            {
                return self.action(Action::Copy, view);
            }
            Key::Ctrl('c') if self.live.running() => return self.action(Action::Stop, view),
            Key::Ctrl('c') => {
                // A delayed interrupt can arrive after completion. It is
                // never a request to throw away a field or close the editor.
                if !self.error {
                    self.notice(if matches!(self.mode, Mode::Canvas) {
                        "No run · q quits"
                    } else {
                        "No run · Esc back"
                    });
                }
                return Ok(());
            }
            _ => (),
        }
        self.notice("");
        if matches!(self.mode, Mode::Canvas) && self.phone {
            let page = self.mobile_page(view);
            let delta = match key {
                Key::Up | Key::Char('k') => Some(-1),
                Key::Down | Key::Char('j') => Some(1),
                Key::PageUp => Some(-page),
                Key::PageDown => Some(page),
                Key::Home => Some(i32::MIN),
                Key::End => Some(i32::MAX),
                Key::Left | Key::Right => return Ok(()),
                _ => None,
            };
            if let Some(delta) = delta {
                self.mobile_by(delta, view);
                return Ok(());
            }
        }
        match &mut self.mode {
            Mode::Recheck(_) => {
                if key == Key::Char('a') {
                    self.action(Action::Recheck, view)?;
                }
            }
            Mode::Secret(entry) => match key {
                Key::Enter | Key::Ctrl('s') => self.credential(credential::Credential::Save)?,
                _ => entry.edit(key)?,
            },
            Mode::Edit(Field::Instruction, _) if key == Key::Tab => {
                self.action(Action::Variables, view)?;
            }
            Mode::Edit(_, input) => match key {
                Key::Enter | Key::Ctrl('s') => self.action(Action::Apply, view)?,
                _ => input.key(key, view.field_width()),
            },
            Mode::Menu(menu) => {
                if let Some(action) = menu.key(key, view.page()) {
                    let switching = matches!(
                        action,
                        Action::File(browser::File::SaveThen(_) | browser::File::DiscardThen(_))
                    );
                    let outcome = self.action(action, view);
                    // A switch can replace the entire editor. A held s or d
                    // must not save or delete from the restored canvas.
                    if switching && matches!(key, Key::Char('s' | 'd')) {
                        self.repeat = repeat::LastInput::Switch(key);
                    }
                    outcome?;
                }
            }
            Mode::Help(guide) if matches!(key, Key::Tab | Key::BackTab) => {
                let next = guide.turn(key == Key::BackTab);
                self.action(Action::Help(next), view)?;
            }
            Mode::Inspect
            | Mode::Help(_)
            | Mode::Review(_)
            | Mode::Binding(_)
            | Mode::Proposal(_) => match key {
                Key::Char(c @ ('P' | 'x' | 'a' | 'y'))
                    if matches!(self.mode, Mode::Proposal(_)) =>
                {
                    use proposals::Command::*;
                    use weave::approval::Resolution;
                    self.proposals(match c {
                        'P' => List,
                        'x' => Ask(Resolution::Revoke),
                        'a' => Ask(Resolution::Allow),
                        _ => Confirm,
                    })?;
                }
                Key::Enter | Key::Char('q' | 'i' | '?')
                    if matches!(self.mode, Mode::Proposal(_)) =>
                {
                    self.cancel(view)
                }
                Key::Char('u') if matches!(self.mode, Mode::Inspect) => {
                    self.escape();
                    self.runs(false)?;
                }
                Key::Char(k @ ('f' | 's')) if matches!(self.mode, Mode::Inspect) => {
                    if let Some((shortcut, action)) = self.inspector_action()
                        && k == shortcut
                    {
                        self.action(action, view)?;
                    }
                }
                Key::Char('b') if matches!(self.mode, Mode::Inspect) => {
                    self.action(Action::SavedInputs, view)?
                }
                Key::Char('c')
                    if matches!(self.mode, Mode::Inspect | Mode::Binding(_))
                        || matches!(&self.mode, Mode::Review(r) if r.command.is_some()) =>
                {
                    self.action(Action::Copy, view)?
                }
                Key::Char('C') if matches!(self.mode, Mode::Inspect) => {
                    self.action(Action::Blocks, view)?
                }
                Key::Char('m') if matches!(&self.mode, Mode::Review(r) if r.combine.is_some()) => {
                    self.ask_combine()?
                }
                Key::Char('y') if matches!(self.mode, Mode::Review(_)) => self.confirm(view)?,
                Key::Enter | Key::Char('q' | 'i' | '?') => self.escape(),
                Key::Tab if matches!(self.mode, Mode::Inspect) => self.next(1, view),
                Key::BackTab if matches!(self.mode, Mode::Inspect) => self.next(-1, view),
                Key::Up | Key::Char('k') => self.scroll = self.scroll.saturating_sub(1),
                Key::Down | Key::Char('j') => self.scroll = self.scroll.saturating_add(1),
                Key::PageUp => self.scroll = self.scroll.saturating_sub(view.page()),
                Key::PageDown => self.scroll = self.scroll.saturating_add(view.page()),
                Key::Home => self.scroll = 0,
                Key::End => self.scroll = usize::MAX,
                _ => (),
            },
            Mode::Place { node, .. } => match key {
                Key::Enter => self.place(view)?,
                Key::Char('q') => self.cancel(view),
                _ => {
                    if let Some((dx, dy)) = arrow(key) {
                        let p = node.position.unwrap();
                        let p = pos(p.x + dx, p.y + dy);
                        node.position = Some(p);
                        let h = card_height(&self.doc.workflow, node);
                        self.reveal(view, p, h);
                    }
                }
            },
            Mode::Wire { from, .. } => match key {
                Key::Enter | Key::Char('w' | 'W' | 'n') => {
                    let index = *from;
                    self.targets(index)?;
                }
                Key::Char('q') => self.cancel(view),
                _ => self.pan_key(key),
            },
            Mode::Pan => match key {
                Key::Enter | Key::Char('p' | 'q') => self.escape(),
                _ => self.pan_key(key),
            },
            Mode::Canvas => {
                if key == Key::Backspace && self.selected_wire.is_some() {
                    self.action(Action::Delete, view)?;
                } else if let Some((dx, dy)) = arrow(key) {
                    if self.selected_wire.is_some() || self.zoom.overview() {
                        self.pan(dx, dy);
                        return Ok(());
                    }
                    let p = self.selected()?.position.unwrap();
                    self.move_node(self.selected, pos(p.x + dx, p.y + dy), view)?;
                } else if let Some(action) = Action::shortcut(key) {
                    self.action(action, view)?;
                } else {
                    match key {
                        Key::Tab => self.next(1, view),
                        Key::BackTab => self.next(-1, view),
                        _ => self.pan_key(key),
                    }
                }
            }
        }
        Ok(())
    }

    fn next(&mut self, delta: i32, view: View) {
        let n = self.graph().nodes.len();
        if n > 0 {
            self.pick(
                (self.selected as i32 + delta).rem_euclid(n as i32) as usize,
                view,
            );
        }
    }

    fn pan_key(&mut self, key: Key) {
        let (dx, dy) = match key {
            Key::Char('h') => (-4, 0),
            Key::Char('l') => (4, 0),
            Key::Char('k') => (0, -2),
            Key::Char('j') => (0, 2),
            _ => arrow(key).unwrap_or_default(),
        };
        self.pan(dx, dy);
    }

    fn pan(&mut self, dx: i32, dy: i32) {
        self.camera = camera(self.camera.x + dx, self.camera.y + dy);
    }

    fn mouse(&mut self, button: Mouse, screen: Point, view: View) -> Result<()> {
        let (x, y) = screen;
        let world = (x + self.camera.x, y - view.y + self.camera.y);
        let mobile = matches!(self.mode, Mode::Canvas) && self.phone;
        if matches!(button, Mouse::ZoomIn | Mouse::ZoomOut) {
            self.grab = None;
            if matches!(self.mode, Mode::Canvas) && view.on_canvas(screen) && !mobile {
                self.set_zoom(if button == Mouse::ZoomIn { 1 } else { -1 }, view);
            }
            return Ok(());
        }
        let wheel = match button {
            Mouse::ScrollUp => Some((0, -1)),
            Mouse::ScrollDown => Some((0, 1)),
            Mouse::ScrollLeft => Some((-1, 0)),
            Mouse::ScrollRight => Some((1, 0)),
            _ => None,
        };
        if let Some((dx, dy)) = wheel {
            if mobile {
                self.notice("");
                self.grab = None;
                self.mobile_by(dy, view);
                return Ok(());
            }
            // Scrolling changes the target under a stationary finger.
            self.grab = None;
            match &mut self.mode {
                Mode::Menu(m) => m.shift(dy as isize),
                Mode::Help(_)
                | Mode::Inspect
                | Mode::Review(_)
                | Mode::Binding(_)
                | Mode::Proposal(_) => {
                    self.scroll = self.scroll.saturating_add_signed(3 * dy as isize)
                }
                Mode::Canvas | Mode::Pan | Mode::Place { .. } | Mode::Wire { .. } => {
                    if let Mode::Wire { tip, .. } = &mut self.mode {
                        *tip = None;
                    }
                    self.pan(4 * dx, 3 * dy);
                }
                _ => (),
            }
            return Ok(());
        }
        // Leaving a button or input cancels the tap, including a swipe
        // that later returns to its origin.
        if matches!(button, Mouse::Drag | Mouse::Up) {
            let left = match &self.grab {
                Some(Grab::Button(action)) => view.button_at(self, screen).as_ref() != Some(action),
                Some(Grab::Overview(i)) => {
                    !view.on_canvas(screen) || self.hit(view, world) != Some(Hit::Card(*i))
                }
                Some(Grab::Target(hit)) => {
                    !view.on_canvas(screen) || self.hit(view, world).as_ref() != Some(hit)
                }
                _ => false,
            };
            if left {
                self.grab = None;
                return Ok(());
            }
        }
        match button {
            Mouse::Down => {
                self.grab = None;
                // Keep the conflict shortcut visible and hittable through
                // release. A different target clears the old notice.
                if !view.conflict_at(self, screen) {
                    self.notice("");
                }
                if let Some(action) = view.button_at(self, screen) {
                    // A swipe or a Stop button changing to Run under a finger
                    // must not launch a workflow. Palette items alone drag out.
                    if matches!(action, Action::Create(_)) {
                        self.action(action, view)?;
                        self.grab = Some(Grab::Place { on_canvas: false });
                    } else {
                        self.grab = Some(Grab::Button(action));
                    }
                    return Ok(());
                }
                if !view.on_canvas(screen) {
                    return Ok(());
                }
                match self.mode {
                    Mode::Place { .. } => {
                        self.position_new(world, view);
                        self.grab = Some(Grab::Place { on_canvas: true });
                    }
                    Mode::Wire { .. } => {
                        if let Some(hit) = self.hit(view, world) {
                            self.grab = Some(Grab::Target(hit));
                        } else {
                            self.grab = Some(Grab::Pan {
                                at: screen,
                                camera: self.camera,
                            });
                        }
                    }
                    Mode::Pan => {
                        self.grab = Some(Grab::Pan {
                            at: screen,
                            camera: self.camera,
                        });
                    }
                    Mode::Canvas if mobile => {
                        self.grab = Some(Grab::Mobile {
                            at: screen,
                            index: self.mobile_hit(view, screen),
                        });
                    }
                    Mode::Canvas => {
                        if let Some(hit) = self.hit(view, world) {
                            let i = hit.index();
                            self.selected_wire = None;
                            if self.zoom.overview() {
                                self.grab = Some(Grab::Overview(i));
                                return Ok(());
                            }
                            self.selected = i;
                            let p = self.zoom.project(self.graph().nodes[i].position.unwrap());
                            if !matches!(hit, Hit::Card(_)) {
                                if matches!(hit, Hit::Input(..)) {
                                    if self.input_wire(hit).is_some() {
                                        self.grab = Some(Grab::Target(hit));
                                        return Ok(());
                                    }
                                    self.check_open(hit)?;
                                }
                                self.mode = Mode::Wire {
                                    from: hit,
                                    tip: None,
                                };
                                self.grab = Some(Grab::Wire);
                            } else {
                                self.grab = Some(Grab::Card {
                                    index: i,
                                    offset: (world.0 - p.x, world.1 - p.y),
                                    preview: None,
                                });
                            }
                        } else {
                            self.grab = Some(Grab::Pan {
                                at: screen,
                                camera: self.camera,
                            });
                        }
                    }
                    _ => (),
                }
            }
            Mouse::Drag => match &mut self.grab {
                Some(Grab::Card {
                    offset, preview, ..
                }) => {
                    *preview = Some(self.zoom.unproject(world.0 - offset.0, world.1 - offset.1));
                }
                Some(Grab::Pan { at, camera }) => {
                    self.camera = viewport::camera(camera.x + at.0 - x, camera.y + at.1 - y);
                }
                Some(Grab::Wire) => {
                    if let Mode::Wire { tip, .. } = &mut self.mode {
                        *tip = Some(world);
                    }
                }
                Some(Grab::Place { on_canvas }) if view.on_canvas(screen) => {
                    *on_canvas = true;
                    self.position_new(world, view);
                }
                _ => (),
            },
            Mouse::Up => match self.grab.take() {
                Some(Grab::Button(action)) => {
                    self.repeat.released(screen);
                    self.action(action, view)?;
                }
                Some(Grab::Overview(index)) => {
                    self.selected = index;
                    self.set_zoom(0, view);
                }
                Some(Grab::Mobile { at, index }) => {
                    let distance = at.1 - y;
                    if distance.abs() >= 2 {
                        let steps = (distance.abs() / 4).max(1);
                        self.mobile_by(distance.signum() * steps, view);
                    } else if let Some(index) = index
                        && self.mobile_hit(view, screen) == Some(index)
                        && at.0.abs_diff(x) < 3
                    {
                        if self.selected == index {
                            self.action(Action::Inspect, view)?;
                        } else {
                            self.pick(index, view);
                        }
                    }
                }
                Some(Grab::Card {
                    index,
                    offset,
                    preview: Some(_),
                }) if view.on_canvas(screen) => {
                    self.move_node(
                        index,
                        self.zoom.unproject(world.0 - offset.0, world.1 - offset.1),
                        view,
                    )?;
                }
                Some(Grab::Pan { at, camera })
                    if matches!(self.mode, Mode::Canvas)
                        && at == screen
                        && camera == self.camera =>
                {
                    self.selected_wire = self.wire_at(view, screen);
                }
                Some(Grab::Target(hit)) if matches!(self.mode, Mode::Canvas) => {
                    self.selected_wire = self.input_wire(hit);
                }
                Some(Grab::Target(hit)) => {
                    if let Mode::Wire { from, .. } = self.mode {
                        self.wire_hit(from, hit, view)?;
                    }
                }
                Some(Grab::Wire) => {
                    if let Mode::Wire { from, tip } = &mut self.mode {
                        let from = *from;
                        if tip.take().is_some()
                            && view.on_canvas(screen)
                            && let Some(hit) = self.hit(view, world)
                            && hit.index() != from.index()
                        {
                            self.wire_hit(from, hit, view)?;
                        }
                    }
                }
                Some(Grab::Place { on_canvas: true }) if view.on_canvas(screen) => {
                    self.position_new(world, view);
                    self.place(view)?;
                }
                _ => (),
            },
            _ => (),
        }
        Ok(())
    }
}

fn arrow(key: Key) -> Option<Point> {
    match key {
        Key::Left => Some((-1, 0)),
        Key::Right => Some((1, 0)),
        Key::Up => Some((0, -1)),
        Key::Down => Some((0, 1)),
        _ => None,
    }
}

pub fn edit(
    path: &Path,
    text: bool,
    mobile: bool,
    jobs: usize,
    interrupt: &AtomicBool,
) -> Result<()> {
    let mut editor = Editor::open(path, jobs)?;
    editor.phone = mobile;
    let mut term = Terminal::open(!text)?;
    if editor.doc.is_published() {
        editor.after_commit(Ok(()), weave::recent::record(editor.doc.path(), None));
    }
    let mut pixels = Pixels::default();
    let mut last: Option<Grid> = None;
    let mut size = Size {
        cols: 0,
        rows: 0,
        pixel_width: 0,
        pixel_height: 0,
    };
    if term.kitty() {
        editor.renderer = Renderer::Kitty;
    }
    let mut pending = None;
    let mut redraw = true;
    let mut bytes = Vec::new();
    let mut output = io::stdout().lock();
    while !editor.quit && !interrupt.load(Ordering::Relaxed) {
        let current = term.size()?;
        ensure!(
            usize::from(current.cols) * usize::from(current.rows) <= 1_000_000,
            "terminal reports an excessive size"
        );
        let view = View::new(current).sidebar(editor.sidebar);
        // Showing an on-screen keyboard can change the height mid-gesture.
        // Decide once, so Down never silently changes from select to move.
        if size.rows == 0 && size.cols == 0 {
            editor.phone |= view.portrait();
        }
        if !term.kitty() && editor.renderer != Renderer::TextOnly {
            editor.renderer = Renderer::TextOnly;
            redraw = true;
            last = None;
        }
        if size != current {
            if size.cols != current.cols || size.rows != current.rows {
                editor.resized(view);
            }
            size = current;
            redraw = true;
            last = None;
        }
        // Size changes may arrive during a blocking read. Discard any old
        // drag before interpreting a queued release against the new viewport.
        while let Some(event) = pending.take() {
            // A PTY can deliver many motions in one packet. Apply each for
            // gesture cancellation, but paint only the newest preview.
            if matches!(event, Event::Mouse(Mouse::Drag, ..)) {
                pending = term.queued_drag();
            }
            if let Err(err) = editor.event(event, view) {
                if err.is::<weave::recovery::StaleRevision>() {
                    // A stale confirmation (including a typed outcome) must
                    // be discarded. Return to a context where u works.
                    if !matches!(editor.mode, Mode::Inspect) {
                        editor.escape();
                    }
                    editor.notice(runs::REFRESH);
                } else if err.is::<weave::document::Conflict>()
                    && matches!(editor.mode, Mode::Canvas)
                {
                    editor.notice(if editor.doc.is_published() {
                        "conflict · O compare"
                    } else {
                        "Name taken · b c copy"
                    });
                    editor.file_conflict = true;
                } else {
                    editor.notice(err.root_cause().to_string());
                }
                editor.error = !err.is::<edit::BusyEdit>();
            }
            redraw = true;
        }
        if editor.live.poll() {
            redraw = true;
            if matches!(editor.mode, Mode::Inspect) {
                editor.live.unread = false;
            }
            if !editor.live.running() {
                editor.mode.run_ended(editor.dirty());
                if !editor.error {
                    editor.notice(if matches!(editor.mode, Mode::Edit(..)) {
                        "Run ended · Apply?"
                    } else {
                        ""
                    });
                }
            }
        }
        if redraw {
            bytes.clear();
            bytes.extend_from_slice(b"\x1b[?2026h");
            let frame = editor.draw(view.sidebar(editor.sidebar), size, &mut pixels, &mut bytes);
            frame.write(last.as_ref(), &mut bytes);
            bytes.extend_from_slice(b"\x1b[0m\x1b[?2026l");
            output.write_all(&bytes)?;
            output.flush()?;
            last = Some(frame);
            redraw = false;
        }
        if editor.quit {
            break;
        }
        let delay = if editor.live.running() {
            Duration::from_millis(16)
        } else {
            Duration::from_millis(120)
        };
        pending = term.read(delay)?;
    }
    bytes.clear();
    pixels.clear(&mut bytes);
    output.write_all(&bytes)?;
    output.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests;
