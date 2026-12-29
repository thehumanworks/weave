use serde_json::json;
use weave::{
    document::{encode, parse},
    model::{DataType, Definition, Edge, Node, Task, Workflow},
};

fn workflow() -> Workflow {
    serde_json::from_value(json!({
        "version":1,
        "definitions":{
            "source":{
                "inputs":{}, "edges":[], "output":"emit.out",
                "nodes":[{"id":"emit","task":{"kind":"shell","command":"echo 42","output":"json"}}]
            },
            "reader":{
                "inputs":{"value":"json"}, "output":"read.out",
                "nodes":[{"id":"read","task":{"kind":"shell","command":"cat","inputs":{"x":"json"}}}],
                "edges":[{"from":"input.value","to":"read.x"}]
            }
        },
        "nodes":[
            {"id":"diff","task":{"use":"source"}},
            {"id":"a","task":{"use":"reader"},"position":{"x":-21,"y":8}},
            {"id":"b","task":{"kind":"shell","command":"cat","inputs":{"data":"json"}}},
            {"id":"merge","task":{"kind":"shell","command":"cat","inputs":{"l":"text","r":"text"}}},
            {"id":"side","task":{"kind":"shell","command":"cat","inputs":{"a":"text","b":"text"}}}
        ],
        "edges":[
            {"from":"diff.out","to":"a.value"},
            {"from":"diff.out","to":"b.data"},
            {"from":"a.out","to":"merge.l"},
            {"from":"b.out","to":"merge.r"},
            {"from":"a.out","to":"side.a"},
            {"from":"merge.out","to":"side.b"}
        ]
    })).unwrap()
}

#[test]
fn capture_shares_typed_inputs_preserves_nodes_and_omits_outgoing_edges() {
    let mut graph = workflow();
    let original = graph.clone();
    let plan = graph.validate().unwrap();
    let mut members = graph.ancestors("merge");
    assert_eq!(members, ["a".into(), "b".into(), "diff".into()].into());
    members.remove("diff");
    let def = graph.package("merge", &members).unwrap();
    assert_eq!(graph, original);
    let Definition::Graph(package) = &def else {
        panic!()
    };
    assert_eq!(package.nodes, graph.nodes[1..4]);
    assert_eq!(package.output, "merge.out");
    assert_eq!(package.inputs, [("diff".into(), DataType::Json)].into());
    let mut expected = graph.edges[..4].to_vec();
    expected[0].from = "input.diff".into();
    expected[1].from = "input.diff".into();
    assert_eq!(package.edges, expected);
    graph.definitions.insert("pair".into(), def);
    assert_eq!(graph.validate().unwrap(), plan);

    graph.nodes.push(Node {
        id: "again".into(),
        task: Task::Use {
            name: "pair".into(),
        },
        position: None,
        max_steps: None,
    });
    graph.edges.push(Edge::new("diff", "again", "diff"));
    let reopened = parse(&encode(&graph).unwrap()).unwrap();
    assert_eq!(reopened, graph);
    let expanded = reopened.validate().unwrap();
    assert_eq!(expanded.len(), plan.len() + 3);
    assert!(expanded.outputs().any(|o| o == ("again", "again/merge")));
}

#[test]
fn output_alone_keeps_distinct_senders_of_the_same_type() {
    let mut graph = workflow();
    let def = graph.package("merge", &Default::default()).unwrap();
    assert_eq!(
        def.inputs(),
        &[("a".into(), DataType::Text), ("b".into(), DataType::Text)].into()
    );
    graph.definitions.insert("join".into(), def);
    graph.draft().unwrap();
}

#[test]
fn unknown_members_and_output_fail_at_capture() {
    let graph = workflow();
    assert!(graph.package("merge", &["missing".into()].into()).is_err());
    assert!(graph.package("missing", &Default::default()).is_err());
}

#[test]
fn draft_rejects_disconnected_members_and_unbound_internal_inputs() {
    for (remove_wire, reason) in [
        (false, "does not feed"),
        (true, "unconnected package input"),
    ] {
        let mut graph = workflow();
        let mut members = graph.ancestors("merge");
        if remove_wire {
            graph.edges.remove(0);
        } else {
            members.insert("side".into());
        }
        let def = graph.package("merge", &members).unwrap();
        graph.definitions.insert("pair".into(), def);
        let error = graph.draft().unwrap_err();
        assert!(format!("{error:#}").contains(reason), "{error:#}");
    }
}

#[test]
fn capture_keeps_decision_arms_distinct_and_deduplicates_only_exact_sources() {
    let mut graph = parse(
        &serde_json::to_vec(&json!({
            "version":1,
            "definitions":{"gate":{"kind":"decision","mode":"if"}},
            "nodes":[
                {"id":"d","task":{"use":"gate"}},
                {"id":"d_true","task":{"kind":"json_input","value":{}}},
                {"id":"merge","task":{"kind":"join","inputs":{
                    "a":"json","b":"json","c":"json","d":"json"
                }}}
            ],
            "edges":[
                {"from":"d.true","to":"merge.a"},
                {"from":"d.false","to":"merge.b"},
                {"from":"d.true","to":"merge.c"},
                {"from":"d_true.out","to":"merge.d"}
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    let capture = |g: &Workflow| {
        let Definition::Graph(p) = g.package("merge", &Default::default()).unwrap() else {
            panic!()
        };
        assert_eq!(p.inputs.len(), 3);
        p.edges
            .into_iter()
            .map(|e| (e.to, e.from))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let bindings = capture(&graph);
    assert_eq!(bindings["merge.a"], bindings["merge.c"]);
    assert_ne!(bindings["merge.a"], bindings["merge.b"]);
    assert_ne!(bindings["merge.a"], bindings["merge.d"]);
    assert_eq!(bindings["merge.d"], "input.d_true");
    graph.edges.reverse();
    assert_eq!(capture(&graph), bindings);
    assert!(graph.package("d", &Default::default()).is_err());
}
