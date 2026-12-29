//! Every success frontier and hook subset in the compensation model.
//! Also check each possible interruption between confirmed undos.
use super::*;
use crate::document::parse;
use crate::process::Outcome;
use std::collections::BTreeSet;

#[test]
fn rollback_orders_and_all_confirmed_prefixes_match_tlc() {
    let mut plan = parse(include_bytes!("../../examples/review.json"))
        .unwrap()
        .validate()
        .unwrap();
    for (s, n) in plan.steps.iter_mut().zip(["a", "b", "c", "d"]) {
        s.id = n.into();
    }
    let mut actual = BTreeSet::new();
    for hooks in 0..16 {
        let mut configured = String::new();
        for (i, step) in plan.steps.iter_mut().enumerate() {
            let enabled = hooks & (1 << i) != 0;
            *step.task.compensate_mut().unwrap() = enabled.then(|| ":".to_owned());
            if enabled {
                configured.push_str(&step.id);
            }
        }
        for mask in 0..16 {
            let mut forward = Vec::<Record>::new();
            let mut succeeded = String::new();
            for (i, step) in plan.steps.iter().enumerate() {
                let mut record = Record::default();
                if step
                    .dependencies
                    .iter()
                    .all(|&j| forward[j].state.value().is_some())
                    && mask & (1 << i) != 0
                {
                    succeeded.push_str(&step.id);
                    record.begin();
                    record.finish(
                        Outcome {
                            stdout: Ok(step.id.clone().into()),
                            stderr: String::new(),
                        },
                        1,
                        false,
                    );
                }
                forward.push(record);
            }
            let mut done = BTreeMap::new();
            let order = undo_order(&plan, &forward, &done);
            let mut names = String::new();
            for (offset, &i) in order.iter().enumerate() {
                let id = &plan.steps[i].id;
                names.push_str(id);
                done.insert(
                    id.clone(),
                    Record {
                        state: State::Failed {
                            error: "undo".into(),
                        },
                        ..Default::default()
                    },
                );
                assert_eq!(undo_order(&plan, &forward, &done), order[offset..]);
                done.insert(id.clone(), forward[i].clone());
                assert_eq!(undo_order(&plan, &forward, &done), order[offset + 1..]);
            }
            actual.insert(
                [succeeded, configured.clone(), names]
                    .map(|s| if s.is_empty() { "-".into() } else { s })
                    .join("\t"),
            );
        }
    }
    let model = include_str!("../../formal/compensation/orders.tsv")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(actual, model);
}

#[test]
fn stored_statuses_round_trip_through_the_report_contract() {
    use Status::*;
    for status in [
        Running,
        Interrupted,
        Succeeded,
        Failed,
        Cancelled,
        RollingBack,
        RollbackInterrupted,
        RollbackFailed,
        RolledBack,
    ] {
        let text = serde_json::to_string(&status).unwrap();
        assert_eq!(text, format!("\"{}\"", status.label()));
        assert_eq!(serde_json::from_str::<Status>(&text).unwrap(), status);
    }
}

#[test]
fn repeated_compensation_matches_tlc_after_every_interruption() {
    // The TLC projection omits the loop headers and local decisions. Compile
    // real occurrences so qualified IDs and topology are part of the check.
    let mut plan = parse(br#"{
        "version":1,
        "nodes":[
            {"id":"seed","task":{"kind":"shell","command":"printf false","output":"json"}},
            {"id":"round","task":{"kind":"loop","format":"json","max_iterations":2}},
            {"id":"generate","task":{"kind":"shell","inputs":{"in":"json"},"command":"cat","output":"json"}},
            {"id":"choose","task":{"kind":"decision","mode":"if"}},
            {"id":"publish","task":{"kind":"shell","inputs":{"in":"json"},"command":"cat"}}
        ],
        "edges":[
            {"from":"seed.out","to":"round.seed"},
            {"from":"round.out","to":"generate.in"},
            {"from":"generate.out","to":"choose.in"},
            {"from":"choose.false","to":"round.again"},
            {"from":"choose.true","to":"publish.in"}
        ]
    }"#).unwrap().validate().unwrap();
    let slots = ["seed", "generate/@1", "generate/@2", "publish"]
        .map(|name| plan.steps.iter().position(|step| step.id == name).unwrap());
    let fixtures = include_str!("../../formal/iteration_undo/orders.tsv");
    assert_eq!(fixtures.lines().count(), 72);
    for row in fixtures.lines() {
        let [outcomes, hooks, names]: [&str; 3] =
            row.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let mut records = vec![Record::default(); plan.len()];
        for (j, i) in slots.into_iter().enumerate() {
            *plan.steps[i].task.compensate_mut().unwrap() =
                (hooks.as_bytes()[j] == b'1').then(|| ":".to_owned());
            records[i].state = match outcomes.as_bytes()[j] {
                b'S' => State::Succeeded {
                    output: "true".into(),
                },
                b'K' => State::Skipped {
                    reason: "unselected".into(),
                },
                b'B' => State::Blocked {
                    error: "dependency".into(),
                },
                b'F' => State::Failed {
                    error: "failed".into(),
                },
                _ => panic!("bad fixture {row}"),
            };
        }
        let expected: Vec<_> = names.split(',').filter(|s| *s != "-").collect();
        let mut done = BTreeMap::new();
        let pending = |done: &BTreeMap<_, _>| {
            undo_order(&plan, &records, done)
                .into_iter()
                .map(|i| plan.steps[i].id.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(pending(&done), expected, "{row}");
        for (j, &name) in expected.iter().enumerate() {
            for state in [
                State::Unknown,
                State::Failed {
                    error: "verify effect".into(),
                },
            ] {
                done.insert(
                    name.to_owned(),
                    Record {
                        state,
                        ..Default::default()
                    },
                );
                assert_eq!(pending(&done), expected[j..], "{row}");
            }
            done.get_mut(name).unwrap().state = State::Succeeded { output: "".into() };
            assert_eq!(pending(&done), expected[j + 1..], "{row}");
        }
    }
}
