use super::combine;
use crate::{
    document::{MAX_BYTES, encode, parse},
    model::{Edge, OnFailure, Position, Primitive, Repeat, Task, Workflow},
    trigger::Trigger,
};

// The unbound result is a valid sketch. Combining must not require a runnable plan.
const SKETCH: &str = r#"{
  "version":1,"edges":[],"nodes":[
    {"id":"a","position":{"x":0,"y":0},"task":{"kind":"json_input","value":{"n":1}}},
    {"id":"b","position":{"x":0,"y":9},"task":{"kind":"json_input","value":{}}},
    {"id":"result","position":{"x":34,"y":0},"task":{"kind":"json_output"}}
  ]}"#;

fn sketch() -> Workflow {
    parse(SKETCH.as_bytes()).unwrap()
}

fn conflict(base: &Workflow, one: &Workflow, two: &Workflow) {
    for graph in [base, one, two] {
        graph.draft().unwrap();
    }
    assert!(combine(base, one, two).is_err());
    assert!(combine(base, two, one).is_err());
}

#[test]
fn independent_edits_keep_positions_and_exact_json_numbers() {
    let base = sketch();
    let mut local = sketch();
    local.nodes[1].position = Some(Position { x: -8, y: 22 });
    local.on_failure = OnFailure::Rollback;
    let literal = SKETCH.replace("\"n\":1", "\"n\":9007199254740993.00");
    let mut disk = parse(literal.as_bytes()).unwrap();
    disk.schema = Some("./v1.json".into());
    let mut expected = disk.clone();
    expected.nodes[1] = local.nodes[1].clone();
    expected.on_failure = local.on_failure;
    let merged = combine(&base, &local, &disk).unwrap();
    assert_eq!(merged, expected);
    assert_eq!(parse(&encode(&merged).unwrap()).unwrap(), expected);
    assert!(merged.validate().is_err());
}

#[test]
fn identical_additions_appear_once_and_new_local_cards_follow_disk_order() {
    let base = sketch();
    let add = |graph: &mut Workflow, id: &str, from: &str, y| {
        let mut node = graph.nodes[2].clone();
        node.id = id.into();
        node.position.as_mut().unwrap().y = y;
        graph.nodes.push(node);
        graph.edges.push(Edge::new(from, id, "in"));
    };
    let mut local = sketch();
    local.edges.push(Edge::new("a", "result", "in"));
    add(&mut local, "both", "a", 10);
    let mut disk = local.clone();
    add(&mut local, "mine", "b", 20);
    add(&mut disk, "theirs", "a", 30);
    let mut expected = disk.clone();
    add(&mut expected, "mine", "b", 20);
    assert_eq!(combine(&base, &local, &disk).unwrap(), expected);

    let mut moved = disk.clone();
    moved.nodes[3].position.as_mut().unwrap().x += 3;
    conflict(&base, &local, &moved);
    disk.edges[0] = Edge::new("b", "result", "in");
    conflict(&base, &local, &disk);
}

#[test]
fn equality_does_not_round_or_normalize_different_edits_to_the_same_card() {
    let value = |n: &str| {
        let text = SKETCH.replace("\"n\":1", &format!("\"n\":{n}"));
        parse(text.as_bytes()).unwrap()
    };
    conflict(&sketch(), &value("1.0"), &value("1e0"));
}

#[test]
fn individually_valid_edits_can_leave_a_trigger_or_a_wire_without_a_source() {
    let base = sketch();
    let mut removed = sketch();
    removed.nodes.remove(0);
    let mut hook = sketch();
    hook.triggers.push(Trigger::Webhook {
        id: "inbox".into(),
        input: Some("a".into()),
    });
    conflict(&base, &hook, &removed);
    let mut other = hook.clone();
    other.triggers[0].set_input(Some("b".into()));
    conflict(&base, &hook, &other);

    let mut wired = sketch();
    wired.edges.push(Edge::new("a", "result", "in"));
    conflict(&base, &wired, &removed);
    let mut text = sketch();
    text.nodes[0].task = Task::Primitive(Primitive::TextInput { value: "x".into() });
    conflict(&base, &wired, &text);
}

#[test]
fn independent_ports_cannot_complete_a_cycle() {
    let mut base = sketch();
    let mut audit = base.nodes[2].clone();
    audit.id = "audit".into();
    audit.position.as_mut().unwrap().y = 10;
    base.nodes.push(audit);
    let mut local = base.clone();
    let mut disk = base.clone();
    local.edges.push(Edge::new("result", "audit", "in"));
    disk.edges.push(Edge::new("audit", "result", "in"));
    conflict(&base, &local, &disk);
}

#[test]
fn loop_changes_stay_together_and_cannot_outlive_their_only_wire() {
    let mut base = sketch();
    base.edges.push(Edge::new("a", "result", "in"));
    let mut repeat = base.clone();
    repeat.loops.push(Repeat {
        start: "a".into(),
        end: "result".into(),
        repeats: 2,
        feedback: None,
    });
    conflict(&base, &repeat, &sketch());
    let mut longer = repeat.clone();
    longer.loops[0].repeats = 3;
    conflict(&base, &repeat, &longer);
}

#[test]
fn even_a_valid_draft_must_fit_after_combining() {
    let base = sketch();
    let mut local = sketch();
    local.schema = Some(String::new());
    let remaining = MAX_BYTES - serde_json::to_vec(&local).unwrap().len();
    local.schema = Some("x".repeat(remaining));
    assert_eq!(encode(&local).unwrap().len(), MAX_BYTES);
    let mut disk = sketch();
    disk.on_failure = OnFailure::Rollback;
    assert!(combine(&base, &local, &disk).is_err());
}
