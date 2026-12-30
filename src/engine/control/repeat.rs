//! Repeat.tla abstracts the arm selector into Start and the native Join into End.
use super::*;

fn diamond(repeats: u32) -> Plan {
    plan(json!({"version":1,
        "loops":[{"start":"start","end":"end","repeats":repeats,"feedback":"start.back"}],
        "nodes":[
            {"id":"context","task":{"kind":"text_input","value":"fixed"}},
            {"id":"start","task":{"kind":"shell","command":"cat","inputs":{"context":"text","back":"text"}}},
            {"id":"route","task":{"kind":"decision","mode":"model","format":"text","arms":[
                {"id":"left","name":"Left","description":"Try left","threshold":0.5},
                {"id":"right","name":"Right","description":"Try right","threshold":0.5}]}},
            {"id":"left","task":{"kind":"shell","command":"cat","inputs":{"in":"text"}}},
            {"id":"right","task":{"kind":"shell","command":"cat","inputs":{"in":"text"}}},
            {"id":"join","task":{"kind":"join","inputs":{"left":"text","right":"text"}}},
            {"id":"end","task":{"kind":"shell","command":"cat","inputs":{"in":"json"}}},
            {"id":"exit","task":{"kind":"text_output"}}
        ],"edges":[
            {"from":"context.out","to":"start.context"},{"from":"start.out","to":"route.in"},
            {"from":"route.left","to":"left.in"},{"from":"route.right","to":"right.in"},
            {"from":"left.out","to":"join.left"},{"from":"right.out","to":"join.right"},
            {"from":"join.out","to":"end.in"},{"from":"end.out","to":"exit.in"}
        ]
    }))
}

// Derive all four outcome columns from committed records and actual dispatches.
fn transition(mut run: Run<'_>, end: usize) -> String {
    let enabled = (0..run.plan.len())
        .filter(|&i| run.start(i))
        .collect::<Vec<_>>();
    let exit = step(&run, "exit");
    match (&run.records[end].state, &enabled[..]) {
        (State::Succeeded { .. }, &[i]) => {
            let input = run.inputs(i);
            if i == exit {
                format!("ok\texit\t0\t{}", input["in"].text().unwrap())
            } else {
                let round = run.plan.steps[i].id.strip_prefix("start/@").unwrap();
                format!("ok\tstart\t{round}\t{}", input["back"].text().unwrap())
            }
        }
        (State::Skipped { .. } | State::Failed { .. }, []) => {
            let skipped = matches!(run.records[end].state, State::Skipped { .. });
            assert_eq!(run.records[end].attempt, u64::from(!skipped));
            for record in &run.records[end + 1..] {
                assert_eq!(record.attempt, 0);
                assert!(matches!(
                    record.state,
                    State::Skipped { .. } | State::Blocked { .. }
                ));
            }
            let report = Report::from_records(run.plan, run.records);
            assert_eq!(report.success, skipped);
            assert!(report.nodes[&report.outputs["end"]].state.value().is_none());
            match report.nodes["exit"].state {
                State::Skipped { .. } if skipped => "skipped\tskip\t0\t0".into(),
                State::Blocked { .. } if !skipped => "failed\tblocked\t0\t0".into(),
                _ => panic!("unexpected exit: {report:?}"),
            }
        }
        _ => panic!(
            "unexpected dispatches {enabled:?} after {:?}",
            run.records[end]
        ),
    }
}

#[test]
fn counted_repeat_transitions_and_payloads_equal_tlc() {
    let oracle = include_str!("../../../formal/repeat/transitions.tsv")
        .lines()
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    for arms in [
        &["left"][..],
        &["right"],
        &["left", "right"],
        &["right", "left"],
    ] {
        let mut actual = BTreeSet::new();
        for repeats in 0..=2 {
            let plan = diamond(repeats);
            // Leave spare worker slots so premature dispatch cannot hide behind capacity.
            let mut run = Run::new(&plan, 4);
            native(&mut run, "context");
            for round in 1..=repeats + 1 {
                let id = |name: &str| format!("{name}/@{round}");
                let start = launch(&mut run, &id("start"));
                let inputs = run.inputs(start);
                assert_eq!(inputs["context"].text(), Some("fixed"));
                let back = inputs["back"].text().unwrap();
                let source = if round == 1 {
                    assert_eq!(back, "");
                    "0"
                } else {
                    back
                };
                let prefix = format!("{repeats}\t{round}\t{source}");
                finish(&mut run, start, &id("start"), false);
                let route = launch(&mut run, &id("route"));
                let end = step(&run, &id("end"));
                let mut skipped = run.clone();
                decide(&mut skipped, route, &[]);
                actual.insert(format!("{prefix}\t{}", transition(skipped, end)));

                decide(&mut run, route, arms);
                let join = step(&run, &id("join"));
                let mut expected = json!({});
                for &arm in arms {
                    let i = launch(&mut run, &id(arm));
                    assert_eq!(run.inputs(i)["in"].text().unwrap(), id("start"));
                }
                for &arm in arms {
                    assert!(!run.start(join));
                    let i = step(&run, &id(arm));
                    finish(&mut run, i, &id(arm), false);
                    expected[arm] = json!(id(arm));
                }
                native(&mut run, &id("join"));
                assert!(run.start(end));
                let payload = run.inputs(end);
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(payload["in"].text().unwrap())
                        .unwrap(),
                    expected
                );
                assert!(!(0..plan.len()).any(|i| run.start(i)));
                let mut failed = run.clone();
                finish(&mut failed, end, "", true);
                actual.insert(format!("{prefix}\t{}", transition(failed, end)));
                finish(&mut run, end, &round.to_string(), false);
                actual.insert(format!("{prefix}\t{}", transition(run.clone(), end)));
            }
        }
        assert_eq!(actual, oracle, "{arms:?}");
    }
}
