//! Counted loops are a property of the graph. Carry the proposed endpoints
//! through the menus, then commit the region and any new input together.
use super::*;
use weave::model::{Primitive, Repeat};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Region {
    // The next free index represents a new loop.
    index: usize,
    start: usize,
    end: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Count {
    Change(usize),
    Configure(Region),
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Command {
    List,
    Edit(usize),
    Start(usize),
    End(usize, usize),
    Feedback(usize),
    Save(Region, u32, Option<String>),
    Remove(usize),
}

impl Region {
    fn install(
        self,
        graph: &mut Workflow,
        repeats: u32,
        feedback: Option<String>,
    ) -> Option<String> {
        let region = Repeat {
            start: graph.nodes[self.start].id.clone(),
            end: graph.nodes[self.end].id.clone(),
            repeats,
            feedback,
        };
        if let Some(slot) = graph.loops.get_mut(self.index) {
            let old = std::mem::replace(slot, region);
            if old.feedback != slot.feedback {
                return release_input(graph, old.feedback);
            }
        } else {
            graph.loops.push(region);
        }
        None
    }
}

impl Editor {
    fn region(&self, index: usize) -> Region {
        let r = &self.graph().loops[index];
        let find = |id: &str| self.graph().nodes.iter().position(|n| n.id == id).unwrap();
        Region {
            index,
            start: find(&r.start),
            end: find(&r.end),
        }
    }

    pub(super) fn loops(&mut self, command: Command, view: View) -> Result<()> {
        use Command::*;
        if self.live.running() {
            self.notice("Stop the run before editing loops");
            return Ok(());
        }
        let graph = self.graph();
        let menu = match command {
            List => {
                let selected = self.selected()?;
                let mut m = Menu::new("Loops");
                m.add('n', "New loop", Action::Loops(Start(graph.loops.len())));
                for (i, r) in graph.loops.iter().enumerate() {
                    m.add(
                        ' ',
                        format!("L{} · {} → {} · +{}", i + 1, r.start, r.end, r.repeats),
                        Action::Loops(Edit(i)),
                    );
                }
                if let Some(i) = self.draft.repeat_members.get(&selected.id) {
                    m.focus = i + 1;
                }
                m
            }
            Edit(i) => {
                let r = &graph.loops[i];
                let mut m = Menu::new(format!("L{} · {} → {}", i + 1, r.start, r.end));
                m.add(
                    'r',
                    format!("Repeats · {} ({} total)", r.repeats, r.repeats + 1),
                    Action::Field(Field::Repeats(Count::Change(i))),
                );
                m.add(
                    'f',
                    format!("Feedback · {}", r.feedback.as_deref().unwrap_or("none")),
                    Action::Loops(Feedback(i)),
                );
                m.add('s', "Change Start and End", Action::Loops(Start(i)));
                m.add('d', "Remove loop", Action::Loops(Remove(i)));
                m
            }
            Start(index) => {
                let mut m = Menu::new("Loop · choose Start");
                let focus = graph
                    .loops
                    .get(index)
                    .map_or(&self.selected()?.id, |r| &r.start);
                for (i, node) in graph.nodes.iter().enumerate() {
                    if matches!(graph.primitive(&node.task), Some(Primitive::Loop { .. }))
                        || self
                            .draft
                            .repeat_members
                            .get(&node.id)
                            .is_some_and(|&n| n != index)
                    {
                        continue;
                    }
                    if node.id == *focus {
                        m.focus = m.items.len();
                    }
                    m.add(' ', &node.id, Action::Loops(End(index, i)));
                }
                ensure!(!m.items.is_empty(), "No free Start · loops cannot overlap");
                m
            }
            End(index, start) => self.ends(index, start)?,
            Feedback(i) => self.feedback(self.region(i), graph.loops[i].repeats),
            Save(region, count, port) => return self.save_loop(region, count, port, view),
            Remove(i) => {
                let mut next = graph.clone();
                let old = next.loops.remove(i);
                let open = release_input(&mut next, old.feedback);
                self.commit(next, self.selected)?;
                self.notice(open.map_or_else(
                    || "Loop removed · z undo".into(),
                    |port| format!("Loop removed · {port} open"),
                ));
                return Ok(());
            }
        };
        self.menu(menu);
        Ok(())
    }

    fn ends(&self, index: usize, start: usize) -> Result<Menu> {
        let graph = self.graph();
        let id = &graph.nodes[start].id;
        let mut m = Menu::new(format!("Choose End · from {id}"));
        // Check a single pass so the planner decides region boundaries, exits
        // and overlap independently of the eventual repeat count.
        let mut trial = graph.clone();
        Region {
            index,
            start,
            end: start,
        }
        .install(&mut trial, 0, None);
        for end in std::iter::once(start).chain((0..graph.nodes.len()).filter(|&i| i != start)) {
            let node = &graph.nodes[end];
            if (start != end && !graph.ancestors(&node.id).contains(id))
                || matches!(
                    graph.primitive(&node.task),
                    Some(Primitive::Decision(_) | Primitive::Loop { .. })
                )
            {
                continue;
            }
            trial.loops[index].end.clone_from(&node.id);
            if trial.draft().is_err() {
                continue;
            }
            if graph.loops.get(index).is_some_and(|r| r.end == node.id) {
                m.focus = m.items.len();
            }
            let label = if start == end {
                format!("{} · same node", node.id)
            } else {
                node.id.clone()
            };
            m.add(
                ' ',
                label,
                Action::Field(Field::Repeats(Count::Configure(Region {
                    index,
                    start,
                    end,
                }))),
            );
        }
        ensure!(
            !m.items.is_empty(),
            "No valid End · only End can feed outside"
        );
        Ok(m)
    }

    pub(super) fn apply_repeats(&mut self, count: Count, repeats: u32) -> Result<()> {
        match count {
            Count::Change(index) => {
                let mut next = self.graph().clone();
                next.loops[index].repeats = repeats;
                self.commit(next, self.selected)?;
                self.notice(format!("L{} · {} total passes", index + 1, repeats + 1));
            }
            Count::Configure(region) => {
                let mut trial = self.graph().clone();
                region.install(&mut trial, repeats, None);
                trial.draft()?;
                self.menu(self.feedback(region, repeats));
            }
        }
        Ok(())
    }

    fn feedback(&self, region: Region, repeats: u32) -> Menu {
        let graph = self.graph();
        let node = &graph.nodes[region.start];
        let end = &graph.nodes[region.end].id;
        let ty = self.draft.outputs[end];
        let mut menu = Menu::new(format!("Feedback · {end}.out ({})", ty.name()));
        let save = |port| Action::Loops(Command::Save(region, repeats, port));
        menu.add(
            'n',
            format!("No feedback · {} total passes", repeats + 1),
            save(None),
        );
        if ty.is_media() {
            return menu;
        }
        let inputs = graph.inputs(&node.task).unwrap();
        let current = graph
            .loops
            .get(region.index)
            .and_then(|r| r.feedback.as_ref());
        let free = inputs.iter().filter_map(|(name, &want)| {
            let target = format!("{}.{name}", node.id);
            (want == ty && !graph.edges.iter().any(|e| e.to == target)).then_some((name, target))
        });
        // Reconnect a retained template input before offering a fresh name.
        let reuse = free.clone().find(|(name, _)| loop_name(name));
        if reuse.is_none()
            && edit::can_extend(&node.task, ty).is_ok()
            && (graph
                .primitive(&node.task)
                .is_some_and(Primitive::is_template)
                || !inputs.values().any(|ty| ty.is_media()))
        {
            let name = edit::unique("loop", |name| inputs.contains_key(name));
            let target = format!("{}.{name}", node.id);
            menu.add(
                'f',
                format!("Add {target} · {}", ty.name()),
                save(Some(target)),
            );
        }
        for (port, target) in free {
            if current == Some(&target) {
                menu.focus = menu.items.len();
            }
            let key = if reuse.as_ref().is_some_and(|(name, _)| *name == port) {
                'f'
            } else {
                ' '
            };
            menu.add(key, format!("Use {target}"), save(Some(target)));
        }
        menu
    }

    fn save_loop(
        &mut self,
        region: Region,
        repeats: u32,
        port: Option<String>,
        view: View,
    ) -> Result<()> {
        let mut next = self.graph().clone();
        let mut notice = format!("L{} · {} total passes", region.index + 1, repeats + 1);
        if let Some(endpoint) = &port {
            let (_, name) = endpoint.split_once('.').unwrap();
            let ty = self.draft.outputs[&next.nodes[region.end].id];
            if let Task::Primitive(p) = &mut next.nodes[region.start].task {
                if let Some(inputs) = p.inputs_mut() {
                    inputs.entry(name.into()).or_insert(ty);
                }
                if p.is_process() {
                    notice = format!("{} · e e → Vars · {notice}", Primitive::reference(name));
                }
            }
        }
        if let Some(open) = region.install(&mut next, repeats, port) {
            notice = format!("{open} open · {notice}");
        }
        self.commit(next, region.start)?;
        self.pick(region.start, view);
        self.notice(notice);
        Ok(())
    }
}

fn loop_name(name: &str) -> bool {
    name == "loop"
        || name
            .strip_prefix("loop_")
            .filter(|s| !s.starts_with('0'))
            .and_then(|s| s.parse::<usize>().ok())
            .is_some_and(|n| (2..=weave::model::MAX_PORTS).contains(&n))
}

// The file records a normal input, without ownership metadata. Prune only
// conventional names that the editor generates and never rewrite instructions.
fn release_input(graph: &mut Workflow, previous: Option<String>) -> Option<String> {
    let previous = previous?;
    let (id, name) = previous.split_once('.')?;
    if loop_name(name)
        && let Some(node) = graph.nodes.iter_mut().find(|n| n.id == id)
        && let Task::Primitive(p) = &mut node.task
        && !p.instruction().contains(&Primitive::reference(name))
        && let Some(inputs) = p.inputs_mut()
    {
        inputs.remove(name);
        return None;
    }
    Some(previous)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn editor(value: Value) -> Editor {
        let g = serde_json::from_value(value).unwrap();
        Editor::load(Document::create(Path::new("unused.json"), g), 1).unwrap()
    }

    fn chain() -> Editor {
        editor(json!({"version":1,"nodes":[
            {"id":"ask","task":{"kind":"codex","prompt":"Improve this "}},
            {"id":"review","task":{"kind":"shell","command":"cat","inputs":{"draft":"text"}}}
        ],"edges":[{"from":"ask.out","to":"review.draft"}]}))
    }

    fn view() -> View {
        View::new(Size {
            cols: 38,
            rows: 20,
            pixel_width: 0,
            pixel_height: 0,
        })
    }

    fn keys(e: &mut Editor, text: &str) {
        for c in text.chars() {
            let key = match c {
                '\n' => Key::Enter,
                '\t' => Key::Tab,
                '\x1b' => Key::Esc,
                '\x15' => Key::Ctrl('u'),
                _ => Key::Char(c),
            };
            e.event(Event::Key(key), view()).unwrap();
        }
    }

    #[test]
    fn feedback_is_atomic_and_survives_rename_prompt_edits_and_history() {
        let mut e = chain();
        let original = e.graph().clone();
        keys(&mut e, "Ln\nj\n2\n\x1b");
        assert!(!e.dirty() && e.undo.is_empty());
        keys(&mut e, "Ln\nj\n2\nf");
        assert_eq!(e.graph().loops[0].feedback.as_deref(), Some("ask.loop"));
        assert!(e.graph().validate().is_ok());
        assert_eq!(e.wired_inputs().collect::<Vec<_>>(), ["loop"]);
        assert!(!e.open_inputs(0).contains(&Hit::Input(0, 0)));
        assert!(
            e.check_open(Hit::Input(0, 0))
                .unwrap_err()
                .to_string()
                .contains("Loop")
        );
        assert!(e.action(Action::Cut(0), view()).is_err());
        assert!(e.action(Action::Delete, view()).is_err());
        keys(&mut e, "z");
        assert_eq!(e.graph(), &original);
        keys(&mut e, "yL\nd");
        assert_eq!(e.graph(), &original);
        keys(&mut e, "zen\x15write\n\ten\x15check\n\t");
        let r = &e.graph().loops[0];
        assert_eq!(
            (&*r.start, &*r.end, r.feedback.as_deref()),
            ("write", "check", Some("write.loop"))
        );
        keys(&mut e, "ee\t\n\n");
        let task = &e.selected().unwrap().task;
        let p = e.graph().primitive(task).unwrap();
        assert!(p.is_template());
        assert_eq!(p.instruction(), "Improve this {{loop.out}}");
        let before = e.graph().clone();
        keys(&mut e, "L\nfn");
        assert_eq!(e.graph().loops[0].feedback, None);
        assert_eq!(e.graph().nodes, before.nodes);
        assert_eq!(e.draft.missing, ["write.loop"]);
        assert!(e.message.contains("write.loop open"));
        keys(&mut e, "L\nff");
        assert_eq!(e.graph(), &before);
        keys(&mut e, "zz");
        assert_eq!(e.graph(), &before);
    }

    #[test]
    fn count_and_boundary_edits_validate_before_commit() {
        let mut e = chain();
        keys(&mut e, "Ln\nj\n256");
        assert!(e.event(Event::Key(Key::Enter), view()).is_err());
        keys(&mut e, "\x15255");
        assert!(e.event(Event::Key(Key::Enter), view()).is_err());
        assert!(!e.dirty());
        keys(&mut e, "\x150\nnL\nr4\n");
        assert_eq!(e.graph().loops[0].repeats, 4);
        keys(&mut e, "L\nsj\n\n1\nf");
        let r = &e.graph().loops[0];
        assert_eq!((&*r.start, &*r.end, r.repeats), ("review", "review", 1));
        assert_eq!(e.selected, 1);
        assert!(e.graph().validate().is_ok());
        keys(&mut e, "L\nd");
        assert_eq!(e.graph(), chain().graph());
    }

    #[test]
    fn json_feedback_avoids_a_busy_name_and_tracks_join_input_renames() {
        let mut e = editor(json!({"version":1,"nodes":[
            {"id":"merge","task":{"kind":"join","inputs":{"loop":"text"}}},
            {"id":"seed","task":{"kind":"shell","command":"true"}}
        ],"edges":[{"from":"seed.out","to":"merge.loop"}]}));
        keys(&mut e, "Ln\n\n1\nf");
        assert_eq!(e.graph().loops[0].feedback.as_deref(), Some("merge.loop_2"));
        assert_eq!(
            e.graph().inputs(&e.selected().unwrap().task).unwrap()["loop_2"],
            weave::model::DataType::Json
        );
        keys(&mut e, "ee2n\x15previous\n");
        assert_eq!(
            e.graph().loops[0].feedback.as_deref(),
            Some("merge.previous")
        );
        assert_eq!(e.graph().edges[0].to, "merge.loop");
        assert!(e.graph().validate().is_ok());
        keys(&mut e, "2");
        for key in ['f', 'd'] {
            assert!(e.event(Event::Key(Key::Char(key)), view()).is_err());
        }
    }

    #[test]
    fn touch_picks_only_reachable_ends_and_compatible_unoccupied_inputs() {
        let mut e = editor(json!({"version":1,"nodes":[
            {"id":"start","task":{"kind":"shell","command":"cat","inputs":{"data":"text","free":"text","wrong":"json"}}},
            {"id":"upstream","task":{"kind":"shell","command":"true"}}
        ],"edges":[{"from":"upstream.out","to":"start.data"}]}));
        let tap = |e: &mut Editor, x, y| {
            for button in [Mouse::Down, Mouse::Up] {
                e.mouse(button, (x, y), view()).unwrap();
            }
        };
        tap(&mut e, 21, 18); // Menu
        tap(&mut e, 8, 12); // Loops
        tap(&mut e, 8, 2); // New loop
        tap(&mut e, 8, 2); // Start
        let Mode::Menu(m) = &e.mode else { panic!() };
        assert_eq!(m.items.len(), 1);
        tap(&mut e, 8, 2); // End
        e.event(Event::Paste("3".into()), view()).unwrap();
        tap(&mut e, 32, 18); // Apply
        let Mode::Menu(m) = &e.mode else { panic!() };
        assert_eq!(m.items.len(), 3);
        assert_eq!(m.items[2].1, "Use start.free");
        tap(&mut e, 8, 6);
        assert_eq!(e.graph().loops[0].feedback.as_deref(), Some("start.free"));
        assert_eq!(e.graph().loops[0].repeats, 3);
        keys(&mut e, "L\nd");
        assert_eq!(e.draft.missing, ["start.free", "start.wrong"]);
    }
}
