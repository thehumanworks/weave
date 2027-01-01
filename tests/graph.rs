use proptest::{prelude::*, test_runner::RngSeed};
use serde_json::{Value, json};
use weave::{
    document::{Document, encode, parse},
    layout::place_missing,
    model::{
        DataType, Edge, Node, OnFailure, Position, Primitive, Shell, Task, WORLD_LIMIT, Workflow,
    },
};

fn phone() -> Value {
    json!({
        "version": 1, "$schema": "./weave.schema.json",
        "nodes": [
            {"id":"diff", "task":{"kind":"shell", "command":"git diff --cached",
                "timeout_ms":5000}, "position":{"x":-5,"y":12}},
            {"id":"review", "task":{"use":"reviewer"}, "position":{"x":31,"y":-3}}
        ],
        "edges": [{"from":"diff.out","to":"review.patch"}],
        "definitions": {
            "critique": {"kind":"claude","model":"fast","prompt":"Review \"staged\"\n変更",
                "inputs":{"diff":"text"},"timeout_ms":180000},
            "reviewer": {
                "inputs":{"patch":"text"},
                "nodes":[{"id":"read","task":{"use":"critique"},"position":{"x":0,"y":0}}],
                "edges":[{"from":"input.patch","to":"read.diff"}],
                "output":"read.out"
            }
        }
    })
}

fn load(value: &Value) -> Workflow {
    parse(&serde_json::to_vec(value).unwrap()).unwrap()
}

#[test]
fn service_tier_requires_a_supported_codex_model() {
    for (kind, model) in [
        ("codex", None),
        ("codex", Some("gpt-daybreak-blue-latest")),
        ("codex", Some("gpt-6.2-sol-custom")),
        ("claude", Some("gpt-6.2-sol")),
        ("pi", Some("gpt-6.3-astra")),
    ] {
        let mut graph = json!({"version":1,"nodes":[
            {"id":"ask","task":{"kind":kind,"model":model,"prompt":"Review."}}
        ],"edges":[]});
        load(&graph).validate().unwrap();
        for tier in ["standard", "fast"] {
            graph["nodes"][0]["task"]["service_tier"] = tier.into();
            let err = load(&graph).validate().unwrap_err();
            assert!(format!("{err:#}").contains("service_tier"));
        }
    }
}

fn reload(graph: &Workflow) -> Workflow {
    let opened = parse(&encode(graph).unwrap()).unwrap();
    assert_eq!(&opened, graph);
    opened
}

fn extended() -> Workflow {
    let saved = load(&phone());
    let mut file: Value = serde_json::from_slice(&encode(&saved).unwrap()).unwrap();
    file["on_failure"] = json!("rollback");
    file["nodes"].as_array_mut().unwrap().extend([
        json!({"id":"check","task":{"kind":"codex","prompt":"Verify","inputs":{"diff":"text"},
            "compensate":"cat > 'review notes'\n"}}),
        json!({"id":"synthesis","task":{"kind":"pi","prompt":"Compare",
            "inputs":{"a":"text","b":"text"}}}),
    ]);
    file["edges"].as_array_mut().unwrap().extend([
        json!({"from":"diff.out","to":"check.diff"}),
        json!({"from":"review.out","to":"synthesis.a"}),
        json!({"from":"check.out","to":"synthesis.b"}),
    ]);
    let mut graph = load(&file);
    let plan = graph.validate().unwrap();
    assert!(place_missing(&mut graph));
    assert!(graph.nodes.iter().all(|node| node.position.is_some()));
    assert_eq!(graph.validate().unwrap(), plan);
    assert_eq!(&graph.nodes[..2], saved.nodes);
    assert_eq!(&graph.edges[..1], saved.edges);
    assert_eq!(graph.definitions, saved.definitions);
    assert_eq!(graph.schema, saved.schema);
    graph
}

fn position() -> impl Strategy<Value = Position> {
    (-WORLD_LIMIT..=WORLD_LIMIT, -WORLD_LIMIT..=WORLD_LIMIT).prop_map(|(x, y)| Position { x, y })
}

type Links = [[bool; 4]; 4];

fn linked_nodes(links: &Links) -> Workflow {
    let mut graph = Workflow::default();
    for (to, row) in links.iter().enumerate() {
        let id = format!("n{to}");
        let mut shell = Shell {
            command: "cat".into(),
            template: false,
            compensate: None,
            inputs: Default::default(),
            output: DataType::Json,
            timeout_ms: None,
        };
        for (from, &linked) in row.iter().enumerate() {
            if linked {
                let port = format!("p{from}");
                shell.inputs.insert(port.clone(), DataType::Json);
                graph.edges.push(Edge::new(&format!("n{from}"), &id, &port));
            }
        }
        graph.nodes.push(Node {
            id,
            task: Task::Primitive(Primitive::Shell(shell)),
            max_steps: None,
            position: None,
        });
    }
    graph
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 64, rng_seed: RngSeed::Fixed(0x5eed), failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn move_disconnect_reconnect_and_reopen(
        edits in prop::collection::vec((0..4usize, prop::option::of(position())), 1..20)
    ) {
        let original = extended();
        let plan = original.validate().unwrap();
        let mut graph = original.clone();
        let mut connected = [true; 4];
        for (index, pos) in edits {
            if pos.is_some() {
                graph.nodes[index].position = pos;
            } else {
                let wire = &original.edges[index];
                if connected[index] {
                    graph.edges.retain(|edge| edge != wire);
                } else {
                    graph.edges.push(wire.clone());
                }
                connected[index] = !connected[index];
            }
            graph = reload(&graph);
            let mut missing = vec![];
            for (edge, wired) in original.edges.iter().zip(connected) {
                if !wired {
                    missing.push(edge.to.clone());
                }
            }
            let mut actual = graph.draft().unwrap().missing;
            actual.sort();
            missing.sort();
            prop_assert_eq!(&actual, &missing);
            prop_assert_eq!(graph.same_tasks_and_wiring(&original), graph.edges == original.edges);
            if missing.is_empty() {
                prop_assert_eq!(&graph.validate().unwrap(), &plan);
            } else {
                prop_assert!(graph.validate().is_err());
            }
        }
    }

    #[test]
    fn literal_sources_and_writer_bindings_survive_edits(
        value in ".{0,80}", n in any::<u64>(), flags in prop::collection::vec(any::<bool>(),0..16),
        position in position(), renamed in "[a-z][a-z0-9_]{0,20}", as_file in any::<bool>(),
    ) {
        // The producer can be renamed independently of the receiving port.
        let mut graph=load(&json!({"version":1,"nodes":[
            {"id":"literal","task":{"kind":"json_input","value":{"kind":value,"value":n,"flags":flags}}},
            {"id":"relay","task":{"kind":"shell","template":true,"command":"{{payload.out}}",
                "inputs":{"payload":"json"},"output":"json"}},
            {"id":"save","task":if as_file {json!({"kind":"file_output","format":"json","path":"result.json"})}
                else {json!({"kind":"json_output"})}}
        ],"edges":[{"from":"literal.out","to":"relay.payload"},{"from":"relay.out","to":"save.in"}]}));
        graph.nodes[0].id=format!("src_{renamed}");
        graph.edges[0].from=format!("src_{renamed}.out");
        let plan=graph.validate().unwrap();
        graph.nodes[2].position=Some(position);
        place_missing(&mut graph);
        let mut reopened=reload(&graph);
        prop_assert_eq!(reopened.nodes[2].position,Some(position));
        prop_assert_eq!(reopened.validate().unwrap(),plan.clone());
        let edge=reopened.edges.remove(0);
        prop_assert!(reload(&reopened).validate().is_err());
        prop_assert_eq!(reopened.draft().unwrap().missing,vec!["relay.payload"]);
        reopened.edges.insert(0,edge);
        prop_assert_eq!(reload(&reopened).validate().unwrap(),plan);
    }

    #[test]
    fn arbitrary_links_match_transitive_closure(
        mut links in any::<Links>(), force_dag in any::<bool>(),
        positions in prop::array::uniform4(position()),
        order in Just([0usize, 1, 2, 3]).prop_shuffle(),
    ) {
        // Unrestricted matrices almost always contain cycles. Exercise valid plans too.
        if force_dag {
            for (i, row) in links.iter_mut().enumerate() {
                row[i..].fill(false);
            }
        }
        let mut graph = linked_nodes(&links);
        let mut reachable = links;
        for via in 0..4 {
            for i in 0..4 {
                for j in 0..4 {
                    reachable[i][j] |= reachable[i][via] && reachable[via][j];
                }
            }
        }
        if (0..4).any(|i| reachable[i][i]) {
            prop_assert!(graph.draft().is_err());
            prop_assert!(graph.validate().is_err());
        } else {
            let plan = graph.validate().unwrap();
            prop_assert_eq!(plan.len(), 4);
            graph.nodes = order.map(|i| graph.nodes[i].clone()).into();
            graph.edges.reverse();
            for (node, p) in graph.nodes.iter_mut().zip(positions) {
                node.position = Some(p);
            }
            prop_assert_eq!(reload(&graph).validate().unwrap(), plan);
        }
    }
}

#[test]
fn rollback_is_opt_in_and_only_accepts_a_string_policy() {
    let mut file = phone();
    let old = load(&file);
    assert_eq!(old.on_failure, OnFailure::Keep);
    let saved = serde_json::to_value(&old).unwrap();
    assert!(saved.get("on_failure").is_none());
    assert!(saved["nodes"][0]["task"].get("compensate").is_none());
    assert!(saved["definitions"]["critique"].get("compensate").is_none());
    file["on_failure"] = json!("keep");
    assert_eq!(load(&file), old);
    file["on_failure"] = json!("rollback");
    let changed = reload(&load(&file));
    assert_eq!(changed.on_failure, OnFailure::Rollback);
    assert_ne!(changed.validate().unwrap(), old.validate().unwrap());
    assert!(!old.same_tasks_and_wiring(&changed));
    for policy in [
        json!({"rollback":null}),
        json!("retry"),
        json!(null),
        json!(1),
    ] {
        file["on_failure"] = policy;
        assert!(parse(&serde_json::to_vec(&file).unwrap()).is_err());
    }
}

#[test]
fn changing_a_hook_invalidates_the_plan_even_in_a_nested_preset() {
    let original = extended();
    for path in [
        "/nodes/0/task",
        "/definitions/critique",
        "/nodes/2/task",
        "/nodes/3/task",
    ] {
        let mut file = serde_json::to_value(&original).unwrap();
        file.pointer_mut(path).unwrap()["compensate"] = json!("cat > '変更'\n");
        let changed = reload(&load(&file));
        assert!(!original.same_tasks_and_wiring(&changed));
        assert_ne!(original.validate().unwrap(), changed.validate().unwrap());
    }
}

#[test]
fn invalid_hook_edit_preserves_the_last_saved_workflow() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("review.json");
    let graph = extended();
    let mut doc = Document::create(&path, graph.clone());
    doc.save()?;
    let Task::Primitive(check) = &mut doc.workflow.nodes[2].task else {
        unreachable!()
    };
    assert_eq!(check.compensate(), Some("cat > 'review notes'\n"));
    *check.compensate_mut().unwrap() = Some(" ".into());
    assert!(doc.save().is_err());
    assert_eq!(Document::open(&path)?.workflow, graph);
    Ok(())
}

#[test]
fn validate_hooks_in_unused_definitions_and_count_each_expansion() {
    let mut file = phone();
    file["definitions"]["unused"] = json!({"kind":"pi", "prompt":"review"});
    for path in ["/nodes/0/task", "/definitions/unused"] {
        for bad in [
            String::new(),
            " \n\t".into(),
            "echo\0".into(),
            "é".repeat(49_153),
        ] {
            file.pointer_mut(path).unwrap()["compensate"] = json!(bad);
            let err = load(&file).draft().unwrap_err();
            assert!(format!("{err:#}").contains("compensate"));
        }
        file.pointer_mut(path).unwrap()["compensate"] = json!("x".repeat(96 * 1024));
        load(&file).validate().unwrap();
    }
    // Including the root hook, 85 commands fit in 8 MiB and 86 do not.
    let mut graph = load(&file);
    for i in 0..85 {
        graph.nodes.push(Node {
            id: format!("copy{i}"),
            task: Task::Use {
                name: "unused".into(),
            },
            max_steps: None,
            position: None,
        });
    }
    let error = graph.validate().unwrap_err();
    assert!(format!("{error:#}").contains("8 MiB"));
    graph.nodes.pop();
    graph.validate().unwrap();
}

#[test]
fn named_inputs_and_configuration_affect_the_plan() {
    let mut graph = extended();
    let plan = graph.validate().unwrap();
    assert!(
        plan.outputs()
            .any(|output| output == ("review", "review/read"))
    );
    graph.edges[2].to = "synthesis.b".into();
    graph.edges[3].to = "synthesis.a".into();
    let swapped = graph.validate().unwrap();
    assert_ne!(plan, swapped);
    let Task::Primitive(Primitive::Pi(agent)) = &mut graph.nodes[3].task else {
        unreachable!()
    };
    agent.prompt.push_str("\nReassess.");
    assert_ne!(swapped, reload(&graph).validate().unwrap());
}

#[test]
fn an_unknown_option_cannot_disappear_on_save() {
    for path in [
        "/nodes/1/task",
        "/definitions/critique",
        "/definitions/reviewer",
    ] {
        let mut file = phone();
        file.pointer_mut(path).unwrap()["future_option"] = json!(true);
        assert!(
            parse(&serde_json::to_vec(&file).unwrap()).is_err(),
            "{path}"
        );
    }
}

#[test]
fn invalid_bindings_are_rejected_even_in_drafts() {
    for (from, to) in [
        ("missing.out", "review.patch"),
        ("diff.err", "review.patch"),
        ("diff.out", "missing.patch"),
        ("diff.out", "review.typo"),
        ("diff", "review.patch"),
        ("input.patch", "review.patch"),
        ("review.out", "review.patch"),
        ("diff.out", "review.patch.extra"),
    ] {
        let mut value = phone();
        value["edges"][0] = json!({"from":from,"to":to});
        assert!(load(&value).draft().is_err(), "{from} -> {to}");
    }
    let mut graph = extended();
    graph.edges.push(Edge::new("check", "synthesis", "a"));
    assert!(graph.draft().is_err());
    graph.edges.pop();
    graph.edges[0].from = "synthesis.out".into();
    assert!(graph.draft().is_err());
    let mut value = phone();
    value["nodes"][0]["task"]["output"] = json!("json");
    assert!(load(&value).draft().is_err());
    value = phone();
    value["nodes"][0]["position"]["y"] = json!(i32::MAX);
    assert!(load(&value).draft().is_err());
}

#[test]
fn invalid_unused_definitions_cannot_hide_behind_a_valid_root() {
    let mut base = phone();
    base["nodes"].as_array_mut().unwrap().pop();
    base["edges"] = json!([]);
    load(&base).validate().unwrap();
    for (path, replacement) in [
        ("/edges", json!([])),
        ("/edges/0/from", json!("input.unknown")),
        ("/inputs/patch", json!("json")),
        ("/inputs", json!({"patch":"text","extra":"text"})),
        ("/output", json!("read.err")),
        ("/nodes/0/task/use", json!("undefined")),
        (
            "/nodes",
            json!([
                {"id":"read","task":{"use":"critique"}},
                {"id":"orphan","task":{"kind":"shell","command":"true"}}
            ]),
        ),
    ] {
        let mut file = base.clone();
        *file["definitions"]["reviewer"].pointer_mut(path).unwrap() = replacement;
        assert!(load(&file).validate().is_err(), "{path}");
    }
    let package = &mut base["definitions"]["reviewer"];
    package["nodes"][0]["task"]["use"] = json!("reviewer");
    package["edges"][0]["to"] = json!("read.patch");
    let error = load(&base).validate().unwrap_err();
    assert!(format!("{error:#}").contains("recursive"));
}
