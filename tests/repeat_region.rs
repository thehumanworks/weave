//! The same 1,024 DAGs and 15 endpoint pairs as formal/region/Check.cfg.
use std::collections::BTreeSet;
use weave::model::{DataType, Edge, Node, Primitive, Repeat, Shell, Task, Workflow};

const N: usize = 5;

fn workflow(edges: &[(usize, usize)]) -> Workflow {
    let mut graph = Workflow::default();
    for node in 0..N {
        let inputs = edges
            .iter()
            .filter(|&&(_, to)| to == node)
            .map(|(from, _)| (format!("n{from}"), DataType::Text))
            .collect();
        graph.nodes.push(Node {
            id: format!("n{node}"),
            task: Task::Primitive(Primitive::Shell(Shell {
                command: "cat".into(),
                inputs,
                output: DataType::Text,
                template: false,
                compensate: None,
                timeout_ms: None,
            })),
            position: None,
            max_steps: None,
        });
    }
    for &(from, to) in edges {
        let source = format!("n{from}");
        graph
            .edges
            .push(Edge::new(&source, &format!("n{to}"), &source));
    }
    graph
}

// In topological order a vertex subset determines a unique candidate path.
// This checks each path directly, independently of the compiler's two scans.
fn path_union(edges: &[(usize, usize)], start: usize, end: usize) -> BTreeSet<usize> {
    let mut body = BTreeSet::new();
    for mask in 0..1 << N {
        let path: Vec<_> = (0..N).filter(|v| mask & (1 << v) != 0).collect();
        if path.first() == Some(&start)
            && path.last() == Some(&end)
            && path.windows(2).all(|w| edges.contains(&(w[0], w[1])))
        {
            body.extend(path);
        }
    }
    body
}

#[test]
fn repeat_members_and_exits_match_all_five_node_dags() {
    let forward: Vec<_> = (0..N)
        .flat_map(|u| (u + 1..N).map(move |v| (u, v)))
        .collect();
    for mask in 0..1 << forward.len() {
        let edges: Vec<_> = forward
            .iter()
            .copied()
            .enumerate()
            .filter(|(i, _)| mask & (1 << i) != 0)
            .map(|(_, edge)| edge)
            .collect();
        let mut graph = workflow(&edges);
        for start in 0..N {
            for end in start..N {
                let case = format!("{edges:?} from {start} to {end}");
                graph.loops = vec![Repeat {
                    start: format!("n{start}"),
                    end: format!("n{end}"),
                    repeats: 1,
                    feedback: None,
                }];
                let body = path_union(&edges, start, end);
                let bypass = edges
                    .iter()
                    .any(|&(u, v)| u != end && body.contains(&u) && !body.contains(&v));
                let draft = graph.draft();
                let plan = graph.validate();
                if body.is_empty() || bypass {
                    assert!(draft.is_err() && plan.is_err(), "{case}");
                    continue;
                }
                let draft = draft.unwrap_or_else(|error| panic!("{case}: {error:#}"));
                let plan = plan.unwrap_or_else(|error| panic!("{case}: {error:#}"));
                let expected = body.iter().map(|v| (format!("n{v}"), 0)).collect();
                assert_eq!(draft.repeat_members, expected, "{case}");
                assert_eq!(plan.len(), N + body.len(), "{case}");
                assert_eq!(plan.outputs().count(), N, "{case}");
                for (node, step) in plan.outputs() {
                    if draft.repeat_members.contains_key(node) {
                        assert_eq!(step, format!("{node}/@2"), "{case}");
                    } else {
                        assert_eq!(step, node, "{case}");
                    }
                }
            }
        }
    }
}
