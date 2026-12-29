use super::*;
use serde_json::json;
use weave::document::parse;

fn editor(value: serde_json::Value) -> Editor {
    let graph = parse(&serde_json::to_vec(&value).unwrap()).unwrap();
    Editor::load(Document::create(Path::new("unused.json"), graph), 4).unwrap()
}

fn screen() -> View {
    View::new(Size {
        cols: 38,
        rows: 20,
        pixel_width: 0,
        pixel_height: 0,
    })
}

#[test]
fn same_spelling_on_opposite_ports_does_not_redirect_a_wire() {
    let e = editor(json!({"version":1,"nodes":[
        {"id":"out","task":{"kind":"shell","command":"echo value"}},
        {"id":"mid","task":{"kind":"shell","command":"cat","inputs":{"out":"text"}}},
        {"id":"end","task":{"kind":"shell","command":"cat","inputs":{"mid":"text"}}}
    ],"edges":[{"from":"out.out","to":"mid.out"},{"from":"mid.out","to":"end.mid"}]}));
    let (scene, nodes) = e.scene();
    let i = nodes.iter().position(|n| n.id == "mid").unwrap();
    let middle = &scene.cards[i];
    assert_eq!(scene.wires[0].points.last(), Some(&middle.ports[1]));
    assert_eq!(scene.wires[1].points[0], middle.ports[0]);
    assert_ne!(middle.ports[0], middle.ports[1]);
}

#[test]
fn a_label_tap_cannot_fall_through_to_another_free_port() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"source","task":{"kind":"shell","command":"true"}},
        {"id":"sink","task":{"kind":"shell","command":"cat","inputs":{"abc":"text","def":"text"}},"position":{"x":3,"y":12}}
    ],"edges":[{"from":"source.out","to":"sink.def"}]}));
    let hit = e.hit((7, 16)).unwrap();
    assert!(matches!(hit, Hit::Input(1, 1)));
    assert!(e.wire_hit(0, hit, screen()).is_err());
    assert_eq!(e.graph().edges.len(), 1);
    assert!(!e.dirty());
}

#[test]
fn rejected_edit_keeps_undo_save_and_redo_available() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"step","task":{"kind":"shell","command":"true"}}
    ],"edges":[]}));
    let original = e.graph().clone();
    e.move_node(0, pos(85, 2), screen()).unwrap();
    e.mode = Mode::Edit(Field::Instruction, Input::new("x".repeat(8 * 1024 * 1024)));
    let err = e.action(Action::Apply, screen()).unwrap_err();
    assert!(err.to_string().contains("8 MiB"));
    e.cancel(screen());
    assert!(e.dirty());
    e.action(Action::Undo, screen()).unwrap();
    assert!(!e.dirty());
    assert_eq!(*e.graph(), original);
    e.action(Action::Redo, screen()).unwrap();
    assert_eq!(e.graph().nodes[0].position, Some(pos(85, 2)));
    assert!(weave::document::encode(e.graph()).is_ok());
}

#[test]
fn touching_another_output_never_invents_an_input() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"one","task":{"kind":"shell","command":"true"}},
        {"id":"two","task":{"kind":"shell","command":"true"}}
    ],"edges":[]}));
    assert!(e.wire_hit(0, Hit::Output(1), screen()).is_err());
    assert!(!e.dirty());
}

#[test]
fn cancelled_taps_do_not_commit_pending_placements_or_wires() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"one","task":{"kind":"shell","command":"true"},"position":{"x":0,"y":0}},
        {"id":"two","task":{"kind":"shell","command":"true"},"position":{"x":0,"y":8}}
    ],"edges":[]}));
    let v = screen();
    e.mode = Mode::Wire { from: 0, tip: None };
    e.mouse(Mouse::Down, (0, 11), v).unwrap();
    e.mouse(Mouse::Drag, (27, 14), v).unwrap();
    e.mouse(Mouse::Up, (27, 14), v).unwrap();
    assert!(!e.dirty());
    assert!(matches!(e.mode, Mode::Wire { .. }));
    e.mode = Mode::Place {
        node: e.graph().nodes[0].clone(),
        moving: true,
    };
    e.mouse(Mouse::Down, (20, 10), v).unwrap();
    e.mouse(Mouse::Drag, (20, 19), v).unwrap();
    e.mouse(Mouse::Up, (20, 19), v).unwrap();
    assert!(!e.dirty());
    assert!(matches!(e.mode, Mode::Place { .. }));
    e.mouse(Mouse::Down, (20, 10), v).unwrap();
    assert!(!e.dirty());
    e.mouse(Mouse::Up, (20, 10), v).unwrap();
    assert!(e.dirty());
}

#[test]
fn two_reviewers_do_not_share_a_vertical_line_into_a_join() {
    let e = editor(json!({"version":1,"nodes":[
        {"id":"low","task":{"kind":"shell","command":"true"},"position":{"x":7,"y":8}},
        {"id":"high","task":{"kind":"shell","command":"true"},"position":{"x":30,"y":1}},
        {"id":"join","task":{"kind":"shell","command":"cat","inputs":{"a":"text","b":"text"}},"position":{"x":57,"y":3}}
    ],"edges":[{"from":"low.out","to":"join.a"},{"from":"high.out","to":"join.b"}]}));
    let (scene, _) = e.scene();
    let [low, high] = &scene.wires[..] else {
        panic!()
    };
    assert_eq!(low.points.last(), Some(&(57, 5)));
    assert_eq!(high.points.last(), Some(&(57, 7)));
    assert_ne!(low.points[1].0, high.points[1].0);
}

#[test]
fn policy_and_hook_survive_edits_history_and_reuse() {
    use weave::model::OnFailure;

    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"ask","task":{"kind":"claude","prompt":"check"}}
    ],"edges":[]}));
    let v = screen();
    let keys = |e: &mut Editor, text: &str| {
        for c in text.chars() {
            let key = if c == '\n' { Key::Enter } else { Key::Char(c) };
            e.event(Event::Key(key), v).unwrap();
        }
    };
    keys(&mut e, "ebundo\n beemore\nep\n");
    assert_eq!(e.graph().on_failure, OnFailure::Rollback);
    assert_eq!(e.graph().definitions["ask_preset"].inputs().len(), 0);
    let saved = serde_json::to_value(e.graph()).unwrap();
    assert_eq!(saved["definitions"]["ask_preset"]["compensate"], "undo");
    assert_eq!(saved["nodes"][0]["task"]["prompt"], "checkmore");
    keys(&mut e, "eb");
    e.action(Action::Clear, v).unwrap();
    keys(&mut e, "\n");
    let Task::Primitive(p) = &e.selected().unwrap().task else {
        panic!()
    };
    assert!(p.compensate().is_none());
    keys(&mut e, "z");
    assert_eq!(saved, serde_json::to_value(e.graph()).unwrap());
}

#[test]
fn uncertain_effect_needs_typed_confirmation_even_after_apply() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"charge","task":{"kind":"shell","command":"true"}}
    ],"edges":[]}));
    let mut v = screen();
    v.cols = 22;
    v.rows = 9;
    let apply = (20, 7);
    e.review_outcome("charge".into(), runs::Check::Forward);
    assert!(matches!(v.button_at(&e, apply), Some(Action::Confirm)));
    // Swiping away and back must not accept a proposal.
    e.mouse(Mouse::Down, apply, v).unwrap();
    e.mouse(Mouse::Drag, (0, 0), v).unwrap();
    e.mouse(Mouse::Up, apply, v).unwrap();
    assert!(matches!(e.mode, Mode::Review(_)));
    e.mouse(Mouse::Down, apply, v).unwrap();
    e.mouse(Mouse::Up, apply, v).unwrap();
    assert!(matches!(e.mode, Mode::Edit(Field::Resolve { .. }, _)));
    assert!(e.action(Action::Apply, v).is_err());
    e.event(Event::Paste("undone".into()), v).unwrap();
    assert!(e.action(Action::Apply, v).is_err());
    e.event(Event::Key(Key::Esc), v).unwrap();
    assert!(!e.live.running() && !e.dirty());
}

fn instruction(e: &Editor) -> (&str, bool) {
    let Task::Primitive(p) = &e.selected().unwrap().task else {
        panic!()
    };
    (p.instruction(), p.is_template())
}

#[test]
fn wiring_prefills_only_the_default_and_undo_restores_the_single_input() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"shell","task":{"kind":"shell","command":"ls -la"}},
        {"id":"other","task":{"kind":"shell","command":"echo other"}},
        {"id":"sink","task":{"kind":"shell","command":"cat"}}
    ],"edges":[]}));
    let v = screen();
    e.wire_hit(0, Hit::Card(2), v).unwrap();
    assert_eq!(instruction(&e), ("{{shell.out}}", true));
    assert!(e.message.contains("{{shell.out}}"));
    e.wire_hit(1, Hit::Card(2), v).unwrap();
    assert_eq!(instruction(&e), ("cat", false));
    assert!(e.message.contains("JSON"));
    e.action(Action::Undo, v).unwrap();
    assert_eq!(instruction(&e), ("{{shell.out}}", true));

    // The alias stays local to the receiving port when its source changes.
    e.action(Action::Cut(0), v).unwrap();
    e.wire_hit(1, Hit::Input(2, 0), v).unwrap();
    assert_eq!(instruction(&e), ("{{shell.out}}", true));
    assert_eq!(e.graph().edges[0].to, "sink.shell");
    e.action(Action::Field(Field::Instruction), v).unwrap();
    e.event(Event::Paste(" > test.txt".into()), v).unwrap();
    e.action(Action::Apply, v).unwrap();
    e.wire_hit(0, Hit::Card(2), v).unwrap();
    assert_eq!(instruction(&e), ("{{shell.out}} > test.txt", true));
    for key in [
        Key::Char('e'),
        Key::Char('e'),
        Key::Tab,
        Key::Down,
        Key::Enter,
        Key::Enter,
    ] {
        e.event(Event::Key(key), v).unwrap();
    }
    assert_eq!(
        instruction(&e),
        ("{{shell.out}} {{shell_2.out}} > test.txt", true)
    );
}

#[test]
fn prompt_variables_keep_the_caret_and_only_offer_wired_local_names() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"source","task":{"kind":"shell","command":"echo note"}},
        {"id":"ask","task":{"kind":"codex","prompt":"Review 🧩","inputs":{"local":"text","empty":"text"}}}
    ],"edges":[]}));
    let v = View::new(Size {
        cols: 22,
        rows: 9,
        pixel_width: 0,
        pixel_height: 0,
    });
    e.wire_hit(0, Hit::Input(1, 1), v).unwrap();
    e.action(Action::Field(Field::Instruction), v).unwrap();
    e.event(Event::Key(Key::Left), v).unwrap();
    e.event(Event::Paste("this ".into()), v).unwrap();
    e.event(Event::Key(Key::Tab), v).unwrap();
    let Mode::Menu(menu) = &e.mode else { panic!() };
    assert_eq!(menu.items.len(), 1);
    assert_eq!(menu.items[0].1, "{{local.out}}");
    e.event(Event::Key(Key::Esc), v).unwrap();
    for point in [(12, 7), (4, 2), (20, 8)] {
        e.mouse(Mouse::Down, point, v).unwrap();
        e.mouse(Mouse::Up, point, v).unwrap();
    }
    assert_eq!(instruction(&e), ("Review this {{local.out}}🧩", true));
    e.action(Action::Undo, v).unwrap();
    assert_eq!(instruction(&e), ("Review 🧩", false));
}

#[test]
fn unchanged_legacy_tokens_remain_literal_and_manual_edits_enable_templates() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"source","task":{"kind":"shell","command":"echo note"}},
        {"id":"sink","task":{"kind":"shell","command":"{{source.out}}"}}
    ],"edges":[]}));
    let v = screen();
    e.wire_hit(0, Hit::Card(1), v).unwrap();
    e.action(Action::Field(Field::Instruction), v).unwrap();
    e.action(Action::Apply, v).unwrap();
    assert_eq!(instruction(&e), ("{{source.out}}", false));
    e.action(Action::Field(Field::Instruction), v).unwrap();
    e.action(Action::Clear, v).unwrap();
    e.event(Event::Key(Key::Tab), v).unwrap();
    e.event(Event::Key(Key::Enter), v).unwrap();
    e.action(Action::Apply, v).unwrap();
    assert_eq!(instruction(&e), ("{{source.out}}", true));
    e.action(Action::Undo, v).unwrap();
    assert_eq!(instruction(&e), ("{{source.out}}", false));
    e.action(Action::Field(Field::Instruction), v).unwrap();
    e.event(Event::Paste(" | sort".into()), v).unwrap();
    e.action(Action::Apply, v).unwrap();
    assert_eq!(instruction(&e), ("{{source.out}} | sort", true));
    e.action(Action::Field(Field::Instruction), v).unwrap();
    e.action(Action::Clear, v).unwrap();
    e.event(Event::Paste("sort".into()), v).unwrap();
    e.action(Action::Apply, v).unwrap();
    assert_eq!(instruction(&e), ("sort", false));
}
