//! Exhaust the *actual* start and completion methods, not a second scheduler.
use std::collections::{BTreeSet, VecDeque};

use super::*;
use crate::document::parse;

fn code(run: &Run<'_>) -> String {
    run.records
        .iter()
        .map(|record| match record.state {
            State::Pending => 'P',
            State::Running => 'R',
            State::Succeeded { .. } => 'S',
            State::Failed { .. } => 'F',
            State::Blocked { .. } => 'B',
            State::Cancelled => panic!("cancellation is outside this projection"),
        })
        .collect()
}

#[test]
fn all_enabled_transitions_equal_tlc_projection() {
    let plan = parse(include_bytes!("../../examples/review.json"))
        .unwrap()
        .validate()
        .unwrap();
    assert_eq!(
        plan.steps.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        ["diff", "claude", "codex", "pi"]
    );
    let fresh = || Run::new(&plan, 2);
    let mut queue = VecDeque::from([fresh()]);
    let mut states = BTreeSet::new();
    let mut transitions = BTreeSet::new();
    while let Some(run) = queue.pop_front() {
        let before = code(&run);
        if !states.insert(before.clone()) {
            continue;
        }
        let mut add = |action, id: &str, next| {
            transitions.insert(format!("{before}\t{action}\t{id}\t{}", code(&next)));
            queue.push_back(next);
        };
        for (i, step) in plan.steps.iter().enumerate() {
            let mut start = run.clone();
            if start.start(i) {
                add("start", &step.id, start);
            } else {
                assert_eq!(code(&start), before);
            }
            for success in [true, false] {
                let mut next = run.clone();
                let finished = if success {
                    Outcome {
                        stdout: Ok(step.id.clone()),
                        stderr: String::new(),
                    }
                } else {
                    failure("exit 7".into())
                };
                if !next.complete(i, finished, 1, false).is_empty() {
                    add(if success { "succeed" } else { "fail" }, &step.id, next);
                } else {
                    assert_eq!(code(&next), before);
                }
            }
        }
        if !before.contains(['P', 'R']) {
            add("reset", "-", fresh());
        }
    }
    let oracle = include_str!("../../formal/transitions.tsv")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(transitions, oracle);
}
