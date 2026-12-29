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
