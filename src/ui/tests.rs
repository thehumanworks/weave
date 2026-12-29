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
