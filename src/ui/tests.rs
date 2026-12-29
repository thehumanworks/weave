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
