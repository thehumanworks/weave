//! TLC comparisons drive the actual compiler, scheduler and native joins.
//! The decision provider is abstracted to a set of selected arm IDs, as in TLC.
use super::*;
use crate::document::parse;
use serde_json::json;
use std::collections::BTreeSet;

mod repeat;

fn plan(graph: serde_json::Value) -> Plan {
    parse(&serde_json::to_vec(&graph).unwrap())
        .unwrap()
        .validate()
        .unwrap()
}

fn step(run: &Run<'_>, name: &str) -> usize {
    run.plan
        .steps
        .iter()
        .position(|s| s.id == name)
        .unwrap_or_else(|| panic!("missing {name}"))
}

fn launch(run: &mut Run<'_>, id: &str) -> usize {
    let i = step(run, id);
    assert!(run.start(i), "not ready: {id}");
    i
}

fn finish(run: &mut Run<'_>, i: usize, value: &str, failed: bool) {
    let result = if failed {
        failure("failure".into())
    } else {
        Outcome {
            stdout: Ok(value.into()),
            stderr: String::new(),
        }
    };
    assert!(run.complete(i, result, None, 0, false).contains(&i));
}

fn native(run: &mut Run<'_>, id: &str) {
    let i = launch(run, id);
    let result = adapter::Invocation {
        run_id: None,
        step: id,
        attempt: run.records[i].attempt,
    }
    .execute(
        &run.plan.steps[i],
        &run.inputs(i),
        &Store::NoMedia,
        &AtomicBool::new(false),
        |_, _| {},
    );
    run.complete(i, result, None, 0, false);
    assert!(run.records[i].state.value().is_some(), "{id}");
}

fn decide(run: &mut Run<'_>, i: usize, selected: &[&str]) {
    let trace = Trace {
        selected: selected.iter().map(|s| s.to_string()).collect(),
        scores: Default::default(),
        reasons: Default::default(),
        model: None,
    };
    let result = Outcome {
        stdout: Ok(run.inputs(i)["in"].clone()),
        stderr: String::new(),
    };
    run.complete(i, result, Some(trace), 0, false);
}

fn branch() -> Plan {
    plan(json!({"version":1,"nodes":[
        {"id":"seed","task":{"kind":"text_input","value":"seed"}},
        {"id":"d","task":{"kind":"decision","mode":"model","format":"text","arms":[
            {"id":"l","name":"Left","description":"Try left","threshold":0.5},
            {"id":"r","name":"Right","description":"Try right","threshold":0.5}]}},
        {"id":"u","task":{"kind":"shell","command":"true"}},
        {"id":"l","task":{"kind":"shell","command":"cat","inputs":{"d":"text","u":"text"}}},
        {"id":"r","task":{"kind":"shell","command":"cat","inputs":{"d":"text"}}},
        {"id":"j","task":{"kind":"join","inputs":{"l":"text","r":"text"}}},
        {"id":"t","task":{"kind":"json_output"}}
    ],"edges":[
        {"from":"seed.out","to":"d.in"},{"from":"d.l","to":"l.d"},
        {"from":"d.r","to":"r.d"},{"from":"u.out","to":"l.u"},
        {"from":"l.out","to":"j.l"},{"from":"r.out","to":"j.r"},{"from":"j.out","to":"t.in"}
    ]}))
}

#[test]
fn branch_endings_equal_tlc_in_both_delivery_orders() {
    let plan = branch();
    let oracle = include_str!("../../formal/branch/endings.tsv")
        .lines()
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    for decision_first in [false, true] {
        for order in [["l", "r"], ["r", "l"]] {
            let mut actual = BTreeSet::new();
            for selected in [vec![], vec!["l"], vec!["r"], vec!["l", "r"]] {
                for failures in 0..8 {
                    let mut run = Run::new(&plan, 2);
                    native(&mut run, "seed");
                    let d = launch(&mut run, "d");
                    let u = launch(&mut run, "u");
                    let j = step(&run, "j");
                    if decision_first {
                        decide(&mut run, d, &selected);
                        finish(&mut run, u, "u", failures & 1 != 0);
                    } else {
                        finish(&mut run, u, "u", failures & 1 != 0);
                        assert!(matches!(run.records[step(&run, "l")].state, State::Pending));
                        decide(&mut run, d, &selected);
                    }
                    let mut running = vec![];
                    for id in order {
                        let i = step(&run, id);
                        if run.start(i) {
                            running.push((i, id));
                        }
                    }
                    for (i, id) in running {
                        assert!(!run.start(j));
                        finish(
                            &mut run,
                            i,
                            id,
                            failures & if id == "l" { 2 } else { 4 } != 0,
                        );
                    }
                    if matches!(run.records[j].state, State::Pending) {
                        native(&mut run, "j");
                        let inputs: BTreeMap<String, String> =
                            serde_json::from_str(run.records[j].state.output().unwrap()).unwrap();
                        assert_eq!(
                            inputs.keys().map(String::as_str).collect::<Vec<_>>(),
                            selected
                        );
                        native(&mut run, "t");
                    }
                    let mut row = vec![if selected.is_empty() {
                        "-".into()
                    } else {
                        selected.concat()
                    }];
                    for name in ["u", "l", "r", "j", "t"] {
                        let record = &run.records[step(&run, name)];
                        let code = match record.state {
                            State::Succeeded { .. } => "S",
                            State::Failed { .. } => "F",
                            State::Blocked { .. } => "B",
                            State::Skipped { .. } => "X",
                            _ => panic!("unfinished {name}"),
                        };
                        assert_eq!(record.attempt, u64::from(matches!(code, "S" | "F")));
                        row.push(code.to_owned());
                    }
                    actual.insert(row.join("\t"));
                }
            }
            assert_eq!(actual, oracle);
        }
    }
}

fn iteration(cap: u32, starts: u32) -> Plan {
    plan(json!({"version":1,"nodes":[
        {"id":"seed","task":{"kind":"json_input","value":{"seed":true}}},
        {"id":"context","task":{"kind":"text_input","value":"fixed"}},
        {"id":"loop","task":{"kind":"loop","format":"json","max_iterations":cap}},
        {"id":"generate","max_steps":starts,"task":{"kind":"shell","command":"cat","inputs":{"previous":"json","context":"text"}}},
        {"id":"left","task":{"kind":"shell","command":"cat","inputs":{"in":"text"}}},
        {"id":"right","task":{"kind":"shell","command":"cat","inputs":{"in":"text"}}},
        {"id":"join","task":{"kind":"join","inputs":{"left":"text","right":"text"}}},
        {"id":"decide","task":{"kind":"decision","mode":"model","format":"json","top_k":1,"arms":[
            {"id":"again","name":"Again","description":"Try again","threshold":0.5},
            {"id":"publish","name":"Publish","description":"Publish now","threshold":0.5}]}},
        {"id":"publish","task":{"kind":"json_output"}}
    ],"edges":[
        {"from":"seed.out","to":"loop.seed"},{"from":"decide.again","to":"loop.again"},
        {"from":"loop.out","to":"generate.previous"},{"from":"context.out","to":"generate.context"},
        {"from":"generate.out","to":"left.in"},{"from":"generate.out","to":"right.in"},
        {"from":"left.out","to":"join.left"},{"from":"right.out","to":"join.right"},
        {"from":"join.out","to":"decide.in"},{"from":"decide.publish","to":"publish.in"}
    ]}))
}

fn review(run: &mut Run<'_>, round: u32) -> usize {
    let g = launch(run, &format!("generate/@{round}"));
    let input = run.inputs(g);
    assert_eq!(input["context"].text(), Some("fixed"));
    if round > 1 {
        assert_eq!(
            input["previous"].text(),
            run.records[step(run, &format!("join/@{}", round - 1))]
                .state
                .output()
        );
    }
    let value = round.to_string();
    finish(run, g, &value, false);
    let left = launch(run, &format!("left/@{round}"));
    let right = launch(run, &format!("right/@{round}"));
    let join = format!("join/@{round}");
    let j = step(run, &join);
    for i in [right, left] {
        assert!(!run.start(j));
        assert_eq!(run.inputs(i)["in"].text(), Some(value.as_str()));
        finish(run, i, &value, false);
    }
    native(run, &join);
    launch(run, &format!("decide/@{round}"))
}

#[test]
fn loop_transitions_and_exact_payloads_equal_tlc() {
    let mut actual = BTreeSet::new();
    for cap in 1..=3 {
        let plan = iteration(cap, cap);
        let mut run = Run::new(&plan, 2);
        native(&mut run, "seed");
        native(&mut run, "context");
        native(&mut run, "loop/@1");
        for round in 1..=cap {
            let d = review(&mut run, round);
            for arm in ["again", "publish", "none"] {
                let mut next = run.clone();
                decide(
                    &mut next,
                    d,
                    if arm == "none" {
                        &[]
                    } else {
                        std::slice::from_ref(&arm)
                    },
                );
                // A restored scheduler can use the exact committed choice.
                let mut next = Run::restore(&plan, 2, next.records);
                let enabled = (0..plan.len())
                    .filter(|&i| next.start(i))
                    .collect::<Vec<_>>();
                let (outcome, target, source) = match &enabled[..] {
                    [i] => {
                        let id = &plan.steps[*i].id;
                        let (name, target) = if let Some(n) = id.strip_prefix("loop/@") {
                            ("loop", n.parse().unwrap())
                        } else {
                            assert_eq!(id, "publish");
                            ("publish", round)
                        };
                        let input = next.inputs(*i);
                        assert_eq!(input.len(), 1);
                        let payload: BTreeMap<String, String> =
                            serde_json::from_str(input.values().next().unwrap().text().unwrap())
                                .unwrap();
                        assert_eq!(payload["left"], payload["right"]);
                        (name, target, payload["left"].parse::<u32>().unwrap())
                    }
                    [] => {
                        let report = Report::from_records(&plan, next.records);
                        let terminal = if report.success {
                            assert!(matches!(
                                report.nodes["publish"].state,
                                State::Skipped { .. }
                            ));
                            "skip"
                        } else {
                            let record = &report.nodes[&plan.steps[d].id];
                            assert!(matches!(record.state, State::Limited { .. }));
                            assert_eq!(record.decision.as_ref().unwrap().selected, ["again"]);
                            "limit"
                        };
                        (terminal, 0, 0)
                    }
                    _ => panic!("more than one enabled successor"),
                };
                actual.insert(format!(
                    "{cap}\t{round}\t{arm}\t{outcome}\t{target}\t{source}"
                ));
            }
            if round < cap {
                decide(&mut run, d, &["again"]);
                native(&mut run, &format!("loop/@{}", round + 1));
            }
        }
    }
    assert_eq!(
        actual,
        include_str!("../../formal/iteration/transitions.tsv")
            .lines()
            .map(str::to_owned)
            .collect()
    );
}

#[test]
fn repair_and_resume_do_not_refund_a_start_or_replay_decisions() {
    let plan = iteration(2, 2);
    let mut run = Run::new(&plan, 2);
    for id in ["seed", "context", "loop/@1"] {
        native(&mut run, id);
    }
    let g = launch(&mut run, "generate/@1");
    finish(&mut run, g, "", true);
    run.retry(Some("generate")).unwrap();
    let d = review(&mut run, 1);
    decide(&mut run, d, &["again"]);
    let mut resumed = Run::restore(&plan, 2, run.records);
    native(&mut resumed, "loop/@2");
    let g2 = step(&resumed, "generate/@2");
    assert!(matches!(resumed.dispatch(g2), Dispatch::Limited(_)));
    assert_eq!(resumed.records[g2].attempt, 0);
    assert_eq!(resumed.records[g].attempt, 2);
    assert_eq!(resumed.records[d].attempt, 1);
    assert_eq!(
        resumed.records[d].decision.as_ref().unwrap().selected,
        ["again"]
    );
    assert!(resumed.retry(None).is_err());
}

#[test]
fn retained_static_failure_does_not_block_a_newly_excluded_branch() {
    let plan = branch();
    let mut run = Run::new(&plan, 2);
    native(&mut run, "seed");
    let d = launch(&mut run, "d");
    let u = launch(&mut run, "u");
    finish(&mut run, d, "", true);
    finish(&mut run, u, "", true);
    run.retry(Some("d")).unwrap();
    launch(&mut run, "d");
    decide(&mut run, d, &["r"]);
    let r = launch(&mut run, "r");
    finish(&mut run, r, "r", false);
    native(&mut run, "j");
    native(&mut run, "t");
    assert!(matches!(
        run.records[step(&run, "l")].state,
        State::Skipped { .. }
    ));
    assert!(!Report::from_records(&plan, run.records.clone()).success);
    let repaired = run.retry(None).unwrap();
    assert_eq!(repaired, [u]);
    launch(&mut run, "u");
    finish(&mut run, u, "u", false);
    assert_eq!(run.records[d].attempt, 2);
    assert!(Report::from_records(&plan, run.records).success);
}

#[test]
fn refusing_a_successor_intent_keeps_an_atomic_if_choice_and_skips() {
    let plan = plan(json!({"version":1,"nodes":[
        {"id":"seed","task":{"kind":"json_input","value":{"again":false}}},
        {"id":"loop","task":{"kind":"loop","format":"json","max_iterations":3}},
        {"id":"d","max_steps":1,"task":{"kind":"decision","mode":"if","pointer":"/again"}},
        {"id":"publish","task":{"kind":"json_output"}}
    ],"edges":[
        {"from":"seed.out","to":"loop.seed"},{"from":"loop.out","to":"d.in"},
        {"from":"d.true","to":"loop.again"},{"from":"d.false","to":"publish.in"}
    ]}));
    let mut run = Run::new(&plan, 2);
    let publish = step(&run, "publish");
    let mut saved = run.records.clone();
    let error = run
        .drive(
            None,
            &Store::NoMedia,
            &AtomicBool::new(false),
            &|_| {},
            |action, changed, records| {
                if action == "start" && changed == [publish] {
                    anyhow::bail!("refused start");
                }
                for &i in changed {
                    saved[i] = records[i].clone();
                }
                Ok(())
            },
        )
        .unwrap_err();
    assert_eq!(error.to_string(), "refused start");
    assert_eq!(saved[publish].attempt, 0);
    let d = step(&run, "d/@1");
    assert_eq!(saved[d].decision.as_ref().unwrap().selected, ["false"]);
    let bytes = serde_json::to_vec(&saved).unwrap();
    let mut resumed = Run::restore(&plan, 2, serde_json::from_slice(&bytes).unwrap());
    resumed
        .drive(
            None,
            &Store::NoMedia,
            &AtomicBool::new(false),
            &|_| {},
            |action, changed, _| {
                if action == "start" {
                    assert_eq!(changed, [publish]);
                }
                Ok(())
            },
        )
        .unwrap();
    let report = Report::from_records(&plan, resumed.records);
    assert!(report.success);
    assert_eq!(report.outputs["d"], "d/@1");
    assert_eq!(report.nodes["d/@1"], saved[d]);
    assert_eq!(
        report.nodes["publish"].state.output(),
        Some(r#"{"again":false}"#)
    );
}

// Generate more rounds than the bounded model, both orders of each join,
// failures on either reviewer and owner restarts between rounds. Every
// expected output here depends on the exact producer round and attempt.
proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config::with_cases(96))]
    #[test]
    fn randomized_iterations_never_reuse_a_value(
        script in proptest::collection::vec((proptest::bool::ANY, 0u8..3, proptest::bool::ANY), 1..=12),
        budget in 1u32..=14,
        exit in 0u8..3,
    ) {
        run_schedule(script,budget,exit);
    }
}

fn check_parallel_reviews(
    run: &mut Run<'_>,
    round: u32,
    draft: &str,
    reverse: bool,
    fail: u8,
) -> serde_json::Value {
    let plan = run.plan;
    let id = |base: &str| format!("{base}/@{round}");
    let mut reviewers = [launch(run, &id("left")), launch(run, &id("right"))];
    if reverse {
        reviewers.reverse();
    }
    let join = step(run, &id("join"));
    for (j, i) in reviewers.into_iter().enumerate() {
        assert!(!run.start(join));
        assert_eq!(run.inputs(i)["in"].text(), Some(draft));
        let value = format!("{}:1", plan.steps[i].id);
        finish(run, i, &value, j + 1 == fail as usize);
    }
    if fail != 0 {
        assert!(matches!(run.records[join].state, State::Blocked { .. }));
        let i = reviewers[fail as usize - 1];
        let other = reviewers[2 - fail as usize];
        let sibling = run.records[other].clone();
        run.retry(Some(&plan.steps[i].id)).unwrap();
        assert!(run.start(i));
        assert_eq!(run.inputs(i)["in"].text(), Some(draft));
        finish(run, i, &format!("{}:2", plan.steps[i].id), false);
        assert_eq!(run.records[other], sibling);
    }
    native(run, &id("join"));
    let expected = |name: &str| {
        let i = step(run, &id(name));
        let retried = fail != 0 && i == reviewers[fail as usize - 1];
        format!("{}:{}", id(name), if retried { 2 } else { 1 })
    };
    json!({"left":expected("left"),"right":expected("right")})
}

fn run_schedule(script: Vec<(bool, u8, bool)>, budget: u32, exit: u8) {
    let cap = script.len() as u32;
    let plan = iteration(cap, budget);
    let mut run = Run::new(&plan, 2);
    native(&mut run, "seed");
    native(&mut run, "context");
    let mut previous = serde_json::json!({"seed":true});
    for (index, (reverse, fail, restart)) in script.into_iter().enumerate() {
        let round = index as u32 + 1;
        let id = |base: &str| format!("{base}/@{round}");
        native(&mut run, &id("loop"));
        let generate = step(&run, &id("generate"));
        if round > budget {
            assert!(matches!(run.dispatch(generate), Dispatch::Limited(_)));
            assert_eq!(run.records[generate].attempt, 0);
            break;
        }
        assert!(run.start(generate));
        let raw = run.inputs(generate);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(raw["previous"].text().unwrap()).unwrap(),
            previous
        );
        let draft = format!("draft-{round}");
        finish(&mut run, generate, &draft, false);

        previous = check_parallel_reviews(&mut run, round, &draft, reverse, fail);
        let d = launch(&mut run, &id("decide"));
        let inputs = run.inputs(d);
        let input = inputs["in"].text().unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(input).unwrap(),
            previous
        );
        // Run real evidence validation so replay is covered as well.
        let reply = json!({"model":"gpt-6-luna","answers":[
            {"name":"again","type":"predicate","probability":if round<cap||exit==2 {1}else{0}},
            {"name":"publish","type":"predicate","probability":if round==cap&&exit==1 {1}else{0}}
        ]});
        let Primitive::Decision(config) = &plan.steps[d].task else {
            unreachable!()
        };
        let trace = decision::evidence(config, input, &reply.to_string()).unwrap();
        run.complete(
            d,
            Outcome {
                stdout: Ok(inputs["in"].clone()),
                stderr: String::new(),
            },
            Some(trace),
            0,
            false,
        );
        if restart {
            let data = serde_json::to_vec(&run.records).unwrap();
            run = Run::restore(&plan, 2, serde_json::from_slice(&data).unwrap());
            run.check_evidence().unwrap();
        }
    }
    let publish = step(&run, "publish");
    if budget >= cap && exit == 1 {
        native(&mut run, "publish");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(run.records[publish].state.output().unwrap())
                .unwrap(),
            previous
        );
    } else {
        assert!(!run.start(publish));
        assert_eq!(run.records[publish].attempt, 0);
    }
    run.check_evidence().unwrap();
    assert!(
        !run.records
            .iter()
            .any(|r| matches!(r.state, State::Pending | State::Running))
    );
    assert_eq!(
        Report::from_records(&plan, run.records).success,
        budget >= cap && exit != 2
    );
}
