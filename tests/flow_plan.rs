//! Whole-graph checks, including branches which would be inactive at runtime.
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;
use weave::{
    document::{encode, parse},
    engine::State,
    model::Workflow,
};

fn load(doc: &Value) -> Workflow {
    parse(&serde_json::to_vec(doc).unwrap()).unwrap()
}

fn reject(doc: &Value, reason: &str) {
    let err = load(doc).validate().unwrap_err();
    assert!(format!("{err:#}").contains(reason), "{err:#}");
}

// In iteration 2 the invariant is still active. It must not launch the Join
// (or any package entry) once the first choice has left the loop.
fn flow() -> Value {
    json!({
        "version":1,
        "definitions":{
            "approve":{"kind":"decision","mode":"if","pointer":"/basis/approved"},
            "start":{"kind":"loop","format":"json","max_iterations":3}
        },
        "nodes":[
            {"id":"seed","task":{"kind":"json_input","value":{"approved":true}}},
            {"id":"invariant","task":{"kind":"json_input","value":{"approved":true}}},
            {"id":"head","task":{"use":"start"}},
            {"id":"review","max_steps":2,"task":{"kind":"join","inputs":{"round":"json","basis":"json"}}},
            {"id":"decide","task":{"use":"approve"}},
            {"id":"publish","task":{"kind":"json_output"}}
        ],
        "edges":[
            {"from":"seed.out","to":"head.seed"},
            {"from":"head.out","to":"review.round"},
            {"from":"invariant.out","to":"review.basis"},
            {"from":"review.out","to":"decide.in"},
            {"from":"decide.false","to":"head.again"},
            {"from":"decide.true","to":"publish.in"}
        ]
    })
}

#[test]
fn only_the_region_repeats_and_invariant_inputs_cannot_revive_a_later_round() {
    let mut graph = load(&flow());
    let plan = graph.validate().unwrap();
    assert_eq!(plan.len(), 12);
    assert!(plan.outputs().any(|pair| pair == ("review", "review/@3")));
    graph.nodes.reverse();
    graph.edges.reverse();
    assert_eq!(
        plan,
        parse(&encode(&graph).unwrap()).unwrap().validate().unwrap()
    );
    let report = plan.run(4, &AtomicBool::new(false), |_| {}).unwrap();
    assert!(report.success, "{report:?}");
    for name in ["head", "review", "decide"] {
        assert_eq!(report.nodes[&format!("{name}/@1")].attempt, 1);
        for round in [2, 3] {
            let record = &report.nodes[&format!("{name}/@{round}")];
            assert!(matches!(record.state, State::Skipped { .. }));
            assert_eq!(record.attempt, 0);
        }
    }
    assert_eq!(report.nodes["publish"].attempt, 1);
    assert_eq!(
        report.nodes["publish"].state.value(),
        report.nodes["review/@1"].state.value()
    );
}

#[test]
fn incomplete_ports_are_reported_once_and_no_ordinary_cycle_is_excused() {
    let mut doc = flow();
    doc["edges"].as_array_mut().unwrap().remove(2);
    let graph = load(&doc);
    assert_eq!(graph.draft().unwrap().missing, ["review.basis"]);
    assert!(graph.validate().is_err());

    let mut doc = flow();
    doc["edges"].as_array_mut().unwrap().remove(4);
    assert_eq!(load(&doc).draft().unwrap().missing, ["head.again"]);
    doc["edges"][0]["from"] = json!("decide.false");
    reject(&doc, "cycle");

    let doc = json!({"version":1, "nodes":[
        {"id":"one","task":{"kind":"shell","command":"cat","inputs":{"again":"text"}}}
    ], "edges":[{"from":"one.out","to":"one.again"}]});
    reject(&doc, "cycle");
}

#[test]
fn invalid_edges_are_rejected_before_any_branch_runs() {
    for (index, source, reason) in [
        (4, "seed.out", "exclusive"),
        (4, "decide.out", "unknown output"),
        (5, "decide.false", "cannot also exit"),
        (5, "review.out", "bypasses"),
        (5, "head.out", "bypasses"),
        (3, "seed.out", "not downstream"),
        (5, "decide.typo", "unknown output"),
    ] {
        let mut doc = flow();
        doc["edges"][index]["from"] = json!(source);
        reject(&doc, reason);
    }
    let mut doc = flow();
    doc["nodes"][0]["task"] = json!({"kind":"text_input","value":"wrong seed type"});
    reject(&doc, "incompatible");
    let mut doc = flow();
    doc["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"other","task":{"kind":"text_output"}}));
    doc["edges"]
        .as_array_mut()
        .unwrap()
        .push(json!({"from":"decide.true","to":"other.in"}));
    reject(&doc, "incompatible");
    let mut doc = flow();
    doc["edges"]
        .as_array_mut()
        .unwrap()
        .push(json!({"from":"decide.true","to":"head.again"}));
    reject(&doc, "multiple sources");
    let mut doc = flow();
    doc["definitions"]["start"]["format"] = json!("text");
    reject(&doc, "incompatible feedback");
    let mut doc = flow();
    doc["definitions"]["approve"] = json!({"kind":"decision","mode":"model","format":"json",
    "arms":[
        {"id":"false","name":"Retry","description":"Retry needed","threshold":0.1},
        {"id":"true","name":"Done","description":"Task complete","threshold":0.5}
    ]});
    reject(&doc, "exclusive");
    doc["definitions"]["approve"]["top_k"] = json!(1);
    load(&doc).validate().unwrap();
}

#[test]
fn reject_overlap_and_repeated_native_writers() {
    let mut doc = flow();
    doc["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"other","task":{"use":"start"}}));
    doc["edges"][1]["from"] = json!("other.out");
    doc["edges"].as_array_mut().unwrap().extend([
        json!({"from":"head.out","to":"other.seed"}),
        json!({"from":"decide.true","to":"other.again"}),
    ]);
    doc["edges"].as_array_mut().unwrap().remove(5);
    reject(&doc, "overlapping");
    let mut doc = flow();
    doc["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"save","task":{"kind":"json_output","path":"intermediate"}}));
    doc["edges"][3]["from"] = json!("save.out");
    doc["edges"]
        .as_array_mut()
        .unwrap()
        .push(json!({"from":"review.out","to":"save.in"}));
    reject(&doc, "multiple writers");
}

#[test]
fn enforce_expanded_and_logical_budgets() {
    let mut doc = flow();
    doc["definitions"]["start"]["max_iterations"] = json!(84);
    doc["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"another","task":{"kind":"text_input","value":"a"}}));
    assert_eq!(load(&doc).validate().unwrap().len(), 256);
    for limit in [85, u32::MAX] {
        doc["definitions"]["start"]["max_iterations"] = json!(limit);
        reject(&doc, "256");
    }
    doc["definitions"]["start"]["max_iterations"] = json!(0);
    reject(&doc, "max_iterations");
    let mut doc = flow();
    doc["nodes"][0]["max_steps"] = json!(0);
    reject(&doc, "max_steps");
    let mut doc = flow();
    doc["nodes"][3]["task"] = json!({"kind":"codex","inputs":{"round":"json","basis":"json"},
        "prompt":"a".repeat(100_000),"output_example":{"basis":{"approved":true}}});
    doc["definitions"]["start"]["max_iterations"] = json!(84);
    reject(&doc, "8 MiB");
}

#[test]
fn boolean_contracts_cross_preset_package_and_forwarding_boundaries() {
    let mut doc = json!({"version":1, "definitions":{
        "agent":{"kind":"pi","prompt":"Review","output_example":{"ok":true}},
        "reviewer":{"nodes":[{"id":"read","task":{"use":"agent"}}],
          "inputs":{},"edges":[],"output":"read.out"},
        "choose":{"inputs":{"review":"json"},"nodes":[
          {"id":"ifnode","task":{"kind":"decision","mode":"if","pointer":"/ok"}},
          {"id":"result","task":{"kind":"json_output"}}],
          "edges":[{"from":"input.review","to":"ifnode.in"},{"from":"ifnode.true","to":"result.in"}],
          "output":"result.out"}
    }, "nodes":[{"id":"review","task":{"use":"reviewer"}},
                {"id":"relay","task":{"kind":"json_output"}},{"id":"publish","task":{"use":"choose"}}],
       "edges":[{"from":"review.out","to":"relay.in"},{"from":"relay.out","to":"publish.review"}]});
    load(&doc).validate().unwrap();
    doc["definitions"]["agent"]["output_example"]["ok"] = json!("yes");
    reject(&doc, "input from review/read");
    doc["nodes"][1]["task"] = json!({"kind":"join", "inputs":{"in":"json"}});
    doc["definitions"]["choose"]["nodes"][0]["task"]["pointer"] = json!("/in/ok");
    reject(&doc, "input from review/read");
    doc["definitions"]["agent"]["output_example"]["ok"] = json!(true);
    load(&doc).validate().unwrap();
    doc["nodes"][0]["max_steps"] = json!(3);
    reject(&doc, "inside a package");
}

#[test]
fn if_checks_join_ports_and_exact_literals_through_forwarders() {
    let mut doc = json!({"version":1, "nodes":[
        {"id":"source","task":{"kind":"json_input","value":{"go":true,"a/b":[null,{"~":false}]}}},
        {"id":"forward","task":{"kind":"decision","mode":"if","pointer":"/go"}},
        {"id":"notes","task":{"kind":"text_input","value":"true"}},
        {"id":"inner","task":{"kind":"join","inputs":{"data":"json","notes":"text"}}},
        {"id":"outer","task":{"kind":"join","inputs":{"review":"json"}}},
        {"id":"pick","task":{"kind":"decision","mode":"if"}}
    ],"edges":[
        {"from":"source.out","to":"forward.in"},
        {"from":"forward.true","to":"inner.data"},
        {"from":"notes.out","to":"inner.notes"},
        {"from":"inner.out","to":"outer.review"},
        {"from":"outer.out","to":"pick.in"}
    ]});
    // Wire the default If first, then edit its pointer.
    assert!(load(&doc).draft().unwrap().missing.is_empty());
    for (pointer, reason) in [
        ("", "Join"),
        ("/review", "Join"),
        ("/review/typo", "typo"),
        ("/review/notes", "text"),
        ("/review/notes/go", "text"),
        ("/review/data", "boolean"),
        ("/review/data/a~1b/0", "boolean"),
        ("/review/data/a~1b/1", "boolean"),
        ("/review/data/a~1b/2/~0", "does not exist"),
        ("/review/data/a~1b/01/~0", "invalid array index"),
    ] {
        doc["nodes"][5]["task"]["pointer"] = json!(pointer);
        reject(&doc, reason);
    }
    doc["nodes"][5]["task"]["pointer"] = json!("/review/data/a~1b/1/~0");
    load(&doc).validate().unwrap();
    doc["nodes"][0]["task"] = json!({"kind":"shell","command":"cat","output":"json"});
    load(&doc).validate().unwrap();
}

#[test]
fn all_expanded_rounds_must_support_the_if_pointer() {
    let mut doc = flow();
    // Only the seed has this field. Feedback passes the entire Join.
    doc["definitions"]["approve"]["pointer"] = json!("/round/approved");
    reject(&doc, "decide/@2");
}

#[test]
fn loops_can_be_packaged_and_follow_each_other_but_cannot_nest() {
    let mut graph = load(&flow());
    assert_eq!(graph.ancestors("head"), ["seed".to_owned()].into());
    let members = graph.ancestors("publish");
    let packaged = graph.package("publish", &members).unwrap();
    graph.definitions.insert("pack".into(), packaged);
    graph.validate().unwrap();

    let mut doc = serde_json::to_value(graph).unwrap();
    doc["nodes"].as_array_mut().unwrap().extend([
        json!({"id":"next","task":{"use":"start"}}),
        json!({"id":"last","task":{"use":"approve"}}),
    ]);
    doc["edges"].as_array_mut().unwrap().extend([
        json!({"from":"decide.true","to":"next.seed"}),
        json!({"from":"next.out","to":"last.in"}),
        json!({"from":"last.false","to":"next.again"}),
    ]);
    assert_eq!(load(&doc).validate().unwrap().len(), 18);
    doc["definitions"]["pack"]["inputs"] = json!({"input":"json"});
    doc["definitions"]["pack"]["nodes"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    doc["definitions"]["pack"]["edges"][0]["from"] = json!("input.input");
    doc["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"inner","task":{"use":"pack"}}));
    doc["edges"][7]["from"] = json!("inner.out");
    doc["edges"]
        .as_array_mut()
        .unwrap()
        .push(json!({"from":"next.out","to":"inner.input"}));
    reject(&doc, "nested loops");
}

#[test]
fn empty_join_is_an_editor_draft_and_media_cannot_be_joined() {
    let mut doc = json!({"version":1,"nodes":[{"id":"collect","task":{"kind":"join","inputs":{}}}],"edges":[]});
    let graph = load(&doc);
    assert!(!graph.draft().unwrap().missing.is_empty());
    assert!(graph.validate().is_err());
    let mut library = flow();
    library["definitions"]["empty"] = doc["nodes"][0]["task"].clone();
    reject(&library, "at least one input");
    doc["nodes"][0]["task"]["inputs"] = json!({"video":"video"});
    assert!(load(&doc).draft().is_err());
}

#[test]
fn all_package_gates_remain_mandatory_even_for_an_internal_join() {
    // The same successful decision supplies both inputs, but only one arm
    // is active. Flattening gates to a set of source indices would run aux.
    let doc = json!({
        "version":1,
        "definitions":{
            "gate":{"kind":"decision","mode":"if","pointer":"/ok"},
            "bundle":{"inputs":{"a":"json","b":"json"},"nodes":[
                {"id":"aux","max_steps":1,"task":{"kind":"shell","command":"exit 71"}},
                {"id":"join","task":{"kind":"join","inputs":{"a":"json","b":"json","c":"text"}}}
            ],"edges":[
                {"from":"input.a","to":"join.a"},
                {"from":"input.b","to":"join.b"},
                {"from":"aux.out","to":"join.c"}
            ],"output":"join.out"}
        },
        "nodes":[
            {"id":"seed","task":{"kind":"json_input","value":{"ok":true}}},
            {"id":"choose","task":{"use":"gate"}},
            {"id":"both","task":{"use":"bundle"}}
        ],
        "edges":[
            {"from":"seed.out","to":"choose.in"},
            {"from":"choose.true","to":"both.a"},
            {"from":"choose.false","to":"both.b"}
        ]
    });
    let plan = load(&doc).validate().unwrap();
    let report = plan.run(4, &AtomicBool::new(false), |_| {}).unwrap();
    assert!(report.success, "{report:?}");
    for name in ["both/aux", "both/join"] {
        assert!(matches!(report.nodes[name].state, State::Skipped { .. }));
        assert_eq!(report.nodes[name].attempt, 0);
    }
}
