//! Exhaust the *actual* start and completion methods, not a second scheduler.
use std::collections::{BTreeSet, VecDeque};

use super::*;
use crate::{document::parse, plan::Candidate};

impl Run<'_> {
    pub(super) fn start(&mut self, i: usize) -> bool {
        matches!(self.dispatch(i), Dispatch::Started)
    }
}

fn code(run: &Run<'_>) -> String {
    run.records
        .iter()
        .map(|record| match record.state {
            State::Pending => 'P',
            State::Running => 'R',
            State::Succeeded { .. } => 'S',
            State::Failed { .. } => 'F',
            State::Blocked { .. } => 'B',
            State::Cancelled => 'C',
            State::Unknown => 'U',
            State::Limited { .. } => 'L',
            State::Skipped { .. } => 'X',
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
                        stdout: Ok(step.id.clone().into()),
                        stderr: String::new(),
                    }
                } else {
                    failure("exit 7".into())
                };
                if !next.complete(i, finished, None, 1, false).is_empty() {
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

// Exhaust the scheduler on every 4-vertex DAG up to topological relabeling.
// Use the original adjacency matrix as the oracle, independently of Plan.
fn dag(mask: usize) -> (Plan, Vec<Vec<usize>>) {
    use serde_json::json;
    let mut sources = vec![Vec::new(); 4];
    let mut edges = Vec::new();
    let mut nodes = Vec::new();
    let mut bit = 1;
    for (dest, parents) in sources.iter_mut().enumerate() {
        let mut inputs = json!({});
        for src in 0..dest {
            if mask & bit != 0 {
                parents.push(src);
                inputs[format!("n{src}")] = json!("text");
                edges.push(json!({"from": format!("n{src}.out"),"to":format!("n{dest}.n{src}")}));
            }
            bit <<= 1;
        }
        nodes.push(json!({
            "id":format!("n{dest}"),
            "task":{"kind":"shell","command":"cat","inputs":inputs}
        }));
    }
    let graph = json!({"version":1,"nodes":nodes,"edges":edges});
    let plan = parse(&serde_json::to_vec(&graph).unwrap())
        .unwrap()
        .validate()
        .unwrap();
    for (i, step) in plan.steps.iter().enumerate() {
        let expected = sources[i]
            .iter()
            .map(|&j| {
                (
                    format!("n{j}"),
                    Binding::Steps(vec![Candidate {
                        index: j,
                        arm: None,
                    }]),
                )
            })
            .collect();
        assert_eq!(step.inputs, expected);
    }
    (plan, sources)
}

// Check all terminal states from the search below. Compute the expected
// outcome independently by walking the original edges once, with every
// re-enabled task succeeding and every retained failure left in place.
fn check_repairs(run: &Run<'_>, sources: &[Vec<usize>]) -> usize {
    let before = code(run);
    let mut count = 0;
    for choice in std::iter::once(None).chain((0..sources.len()).map(Some)) {
        let name = choice.map(|i| run.plan.steps[i].id.as_str());
        let selected =
            |i| choice.is_none_or(|j| i == j) && matches!(before.as_bytes()[i], b'F' | b'C');
        let mut next = run.clone();
        let changes = next.retry(name);
        if !(0..sources.len()).any(selected) {
            assert!(changes.is_err());
            assert_eq!(run.records, next.records);
            continue;
        }
        count += 1;
        let changed = changes.unwrap();
        let mut expected = before.clone().into_bytes();
        for (i, parents) in sources.iter().enumerate() {
            if selected(i) || expected[i] == b'B' {
                let blocked = parents
                    .iter()
                    .any(|&j| matches!(expected[j], b'F' | b'C' | b'B'));
                expected[i] = if blocked { b'B' } else { b'P' };
            } else {
                assert_eq!(run.records[i], next.records[i]);
            }
            if run.records[i] != next.records[i] {
                assert!(changed.contains(&i), "missing journal change");
            }
        }
        assert_eq!(code(&next).as_bytes(), expected);
        for (i, &state) in expected.iter().enumerate() {
            if state == b'P' {
                assert!(next.start(i));
                let outcome = Outcome {
                    stdout: Ok("retry".into()),
                    stderr: String::new(),
                };
                next.complete(i, outcome, None, 0, false);
            } else if state == b'B' {
                // Re-blocking must not name a now successful prerequisite.
                assert!(sources[i].iter().any(|&j| {
                    let cause = &next.records[j].state;
                    cause.value().is_none()
                        && next.records[i].state.error()
                            == Some(format!("n{j} {}", cause.label()).as_str())
                }));
            } else {
                assert_eq!(run.records[i], next.records[i]);
            }
        }
        assert!(!code(&next).contains(['P', 'R']));
        if choice.is_none() {
            assert!(next.records.iter().all(|r| r.state.value().is_some()));
        }
    }
    count
}

// A stop is a one-way switch. Every process eventually supplies one terminal
// result. At this abstraction local transitions cannot loop without progress.
fn rank(phase: &str, stopping: bool) -> usize {
    usize::from(!stopping)
        + phase
            .bytes()
            .map(|s| match s {
                b'P' => 2,
                b'R' => 1,
                _ => 0,
            })
            .sum::<usize>()
}

#[test]
fn all_small_dags_progress_with_contention_and_stop_at_any_point() {
    let mut states = 0;
    let mut edges = 0;
    let mut repairs = 0;
    for mask in 0..64 {
        let (plan, sources) = dag(mask);
        for jobs in 1..=4 {
            let mut queue = VecDeque::from([(Run::new(&plan, jobs), false)]);
            let mut seen = BTreeSet::new();
            while let Some((run, stop)) = queue.pop_front() {
                let before = code(&run);
                if !seen.insert((before.clone(), stop)) {
                    continue;
                }
                states += 1;
                assert_eq!(run.running, before.matches('R').count());
                assert!(run.running <= jobs);
                assert!(stop || !before.contains('C'));
                let mut advance = |next, cancelling: bool| {
                    let after = code(&next);
                    assert_eq!(next.running, after.matches('R').count());
                    assert!(rank(&after, cancelling) < rank(&before, stop));
                    for (a, b) in before.bytes().zip(after.bytes()) {
                        if !matches!(a, b'P' | b'R') {
                            assert_eq!(a, b, "terminal states must stick");
                        }
                    }
                    edges += 1;
                    queue.push_back((next, cancelling));
                };
                let mut progressed = false;
                for (i, &state) in before.as_bytes().iter().enumerate() {
                    let parents = || sources[i].iter().map(|&j| before.as_bytes()[j]);
                    let ready = parents().all(|p| p == b'S');
                    let failed = parents().any(|p| matches!(p, b'F' | b'B' | b'C'));
                    assert_eq!(state == b'B', failed, "mask {mask}, state {before}");
                    if !matches!(state, b'P' | b'B') {
                        assert!(ready);
                    }
                    if !stop {
                        let mut next = run.clone();
                        let started = next.start(i);
                        assert_eq!(started, state == b'P' && ready && run.running < jobs);
                        if started {
                            progressed = true;
                            advance(next, false);
                        }
                    } else if state == b'P' {
                        assert!(!ready);
                    }
                    if state == b'R' {
                        progressed = true;
                        for success in [true, false] {
                            let mut next = run.clone();
                            let outcome = if success {
                                Outcome {
                                    stdout: Ok(i.to_string().into()),
                                    stderr: String::new(),
                                }
                            } else {
                                failure("failed".into())
                            };
                            next.complete(i, outcome, None, 0, stop);
                            assert!(match &next.records[i].state {
                                State::Cancelled => stop,
                                State::Succeeded { output } =>
                                    success && output.text() == Some(i.to_string().as_str()),
                                State::Failed { .. } => !stop && !success,
                                _ => false,
                            });
                            advance(next, stop);
                        }
                    }
                }
                assert_eq!(
                    progressed,
                    before.contains(['P', 'R']),
                    "stalled {mask} {before}"
                );
                if !progressed {
                    repairs += check_repairs(&run, &sources);
                }
                if progressed && !stop {
                    let mut next = run.clone();
                    next.settle(0, true);
                    advance(next, true);
                }
            }
        }
    }
    eprintln!("{states} reachable states, {edges} action checks, {repairs} repairs");
}

// Collect the complete set of enabled restart choices at every terminal
// state reached by the real scheduler. The model does not include stop.
#[test]
fn restart_decisions_equal_tlc_projection() {
    let plan = parse(include_bytes!("../../examples/review.json"))
        .unwrap()
        .validate()
        .unwrap();
    let fresh = || Run::new(&plan, 2);
    let mut actual = BTreeSet::new();
    for mask in 0..(1 << plan.len()) {
        let mut run = fresh();
        for i in 0..plan.len() {
            if !run.start(i) {
                continue;
            }
            let outcome = if mask & (1 << i) == 0 {
                Outcome {
                    stdout: Ok(format!("review-{i}").into()),
                    stderr: String::new(),
                }
            } else {
                failure("review failed".into())
            };
            run.complete(i, outcome, None, 0, false);
        }
        let before = code(&run);
        assert!(!before.contains(['P', 'R']));
        actual.insert(format!("{before}\tfresh\t-\t{}", code(&fresh())));
        for choice in std::iter::once(None).chain(plan.steps.iter().map(|s| Some(s.id.as_str()))) {
            let mut next = run.clone();
            if next.retry(choice).is_ok() {
                for (old, new) in run.records.iter().zip(&next.records) {
                    if old.state.value().is_some() {
                        assert_eq!(old, new);
                    }
                }
                actual.insert(format!(
                    "{before}\tretry\t{}\t{}",
                    choice.unwrap_or("-"),
                    code(&next)
                ));
            }
        }
    }
    let oracle = include_str!("../../formal/retry/transitions.tsv")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(actual, oracle);
}

#[test]
fn late_stop_keeps_completed_output_and_closes_newly_ready_work() {
    let plan = parse(include_bytes!("../../examples/review.json"))
        .unwrap()
        .validate()
        .unwrap();
    let mut run = Run::new(&plan, 2);
    assert!(run.start(0));
    let result = Outcome {
        stdout: Ok("already committed".into()),
        stderr: String::new(),
    };
    run.complete(0, result, None, 1, true);
    assert_eq!(code(&run), "SCCB");
    run.retry(Some("claude")).unwrap();
    assert_eq!(code(&run), "SPCB");
    assert_eq!(run.records[0].state.output(), Some("already committed"));
    assert!(run.start(1));
    assert_eq!(run.records[1].attempt, 1);
}
