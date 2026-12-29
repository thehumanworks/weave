//! Fill gaps in the saved world, independently of the terminal size.
use std::collections::{HashMap, VecDeque};

use crate::model::{Node, Position, WORLD_LIMIT, Workflow};

pub const CARD_WIDTH: u16 = 22;
const PITCH: i32 = CARD_WIDTH as i32 + 5;
const GAP: i32 = 2;

pub fn card_height(graph: &Workflow, node: &Node) -> u16 {
    let count = graph
        .inputs(&node.task)
        .map_or(0, |ports| ports.len())
        .max(graph.output_names(&node.task).len());
    (5 + 2 * count.saturating_sub(1)).min(u16::MAX as usize) as u16
}

#[derive(Default)]
struct Card {
    parents: Vec<usize>,
    children: Vec<usize>,
    layer: usize,
    height: i32,
    origin: Position,
}

// Compute longest-path layers. Drafts can have dangling wires and cycles.
// Any layer assigned before the ready queue stalls is still usable for drawing.
fn cards(graph: &Workflow) -> Vec<Card> {
    let mut cards: Vec<_> = graph
        .nodes
        .iter()
        .map(|node| Card {
            height: card_height(graph, node).into(),
            ..Card::default()
        })
        .collect();
    let ids: HashMap<_, _> = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, node)| (node.id.as_str(), i))
        .collect();
    let index = |port: &str| ids.get(port.split_once('.')?.0).copied();
    for edge in graph.edges.iter().filter(|e| !graph.feedback(e)) {
        if let (Some(a), Some(b)) = (index(&edge.from), index(&edge.to)) {
            cards[a].children.push(b);
            cards[b].parents.push(a);
        }
    }

    let mut pending: Vec<_> = cards.iter().map(|c| c.parents.len()).collect();
    let mut ready: VecDeque<_> = (0..cards.len()).filter(|&i| pending[i] == 0).collect();
    while let Some(i) = ready.pop_front() {
        for k in 0..cards[i].children.len() {
            let child = cards[i].children[k];
            cards[child].layer = cards[child].layer.max(cards[i].layer + 1);
            pending[child] -= 1;
            if pending[child] == 0 {
                ready.push_back(child);
            }
        }
    }
    cards
}

// Center each layer within the height of its connected component.
fn arrange_component(cards: &mut [Card], seen: &mut [bool], seed: usize) -> (Vec<usize>, i32) {
    let mut component = vec![seed];
    seen[seed] = true;
    let mut next = 0;
    while next < component.len() {
        let card = &cards[component[next]];
        for &i in card.parents.iter().chain(&card.children) {
            if !seen[i] {
                component.push(i);
                seen[i] = true;
            }
        }
        next += 1;
    }
    component.sort_unstable_by_key(|&i| (cards[i].layer, i));
    let mut heights = vec![0i32; cards[*component.last().unwrap()].layer + 1];
    for &i in &component {
        heights[cards[i].layer] += cards[i].height + GAP;
    }
    let span = *heights.iter().max().unwrap();
    for h in &mut heights {
        *h = (span - *h) / 2;
    }
    for &i in &component {
        let card = &mut cards[i];
        card.origin = Position {
            x: card.layer as i32 * PITCH,
            y: heights[card.layer],
        };
        heights[card.layer] += card.height + GAP;
    }

    (component, span)
}

// Follow moved sources. Keep siblings spread out and center joins on their inputs.
fn target(graph: &Workflow, cards: &[Card], i: usize, offset: Position) -> Position {
    let card = &cards[i];
    let mut x = None;
    let mut centers = 0i32;
    let mut count = 0;
    for &j in &card.parents {
        if let Some(p) = graph.nodes[j].position {
            let parent = &cards[j];
            if card.parents.len() == 1
                && parent
                    .children
                    .iter()
                    .any(|&k| k != i && cards[k].parents.len() == 1)
            {
                return Position {
                    x: p.x + PITCH,
                    y: p.y + card.origin.y - parent.origin.y,
                };
            }
            x = x.max(Some(p.x + PITCH));
            centers += p.y + parent.height / 2;
            count += 1;
        }
    }
    match x {
        Some(x) => Position {
            x,
            y: centers.div_euclid(count) - card.height / 2,
        },
        None => Position {
            x: card.origin.x + offset.x,
            y: card.origin.y + offset.y,
        },
    }
}

/// Fill only absent top-level coordinates, returning whether the draft changed.
pub fn place_missing(graph: &mut Workflow) -> bool {
    if graph.nodes.iter().all(|node| node.position.is_some()) {
        return false;
    }
    let mut cards = cards(graph);
    let mut occupied = Vec::new();
    for (node, card) in graph.nodes.iter().zip(&cards) {
        if let Some(p) = node.position {
            if ![p.x, p.y]
                .into_iter()
                .all(|v| (-WORLD_LIMIT..=WORLD_LIMIT).contains(&v))
            {
                return false;
            }
            occupied.push((p, card.height));
        }
    }
    let mut seen = vec![false; cards.len()];
    let mut top = 0;
    for seed in 0..cards.len() {
        if seen[seed] {
            continue;
        }
        let (component, span) = arrange_component(&mut cards, &mut seen, seed);
        // Translate from the first saved card, even if it is a sink.
        let offset = component
            .iter()
            .find_map(|&i| {
                let p = graph.nodes[i].position?;
                Some(Position {
                    x: p.x - cards[i].origin.x,
                    y: p.y - cards[i].origin.y,
                })
            })
            .unwrap_or_else(|| {
                let y = top;
                top += span;
                Position { x: 0, y }
            });
        for i in component {
            if graph.nodes[i].position.is_some() {
                continue;
            }
            let card = &cards[i];
            let target = target(graph, &cards, i, offset);
            let p = nearest(target, card.height, &occupied);
            occupied.push((p, card.height));
            graph.nodes[i].position = Some(p);
        }
    }
    true
}

// At the desired x, each nearby card rules out an interval of top rows.
// Sweep both ways for the closest gap. A valid draft fits in one column.
fn nearest(target: Position, height: i32, occupied: &[(Position, i32)]) -> Position {
    let x = target.x.clamp(-WORLD_LIMIT, WORLD_LIMIT);
    let y = target.y.clamp(-WORLD_LIMIT, WORLD_LIMIT);
    let mut blocked: Vec<_> = occupied
        .iter()
        .filter(|(p, _)| (x - p.x).abs() < i32::from(CARD_WIDTH) + GAP)
        .map(|(p, h)| (p.y - height - GAP, p.y + h + GAP))
        .collect();
    blocked.sort_unstable();
    let mut below = y;
    for &(a, b) in &blocked {
        if a < below && below < b {
            below = b;
        }
    }
    let mut above = y;
    for &(a, b) in blocked.iter().rev() {
        if a < above && above < b {
            above = a;
        }
    }
    let y = if below > WORLD_LIMIT || (above >= -WORLD_LIMIT && y - above < below - y) {
        above
    } else {
        below
    };
    Position { x, y }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Edge, Primitive, Shell, Task};
    use proptest::prelude::*;

    fn node(id: &str, inputs: usize) -> Node {
        Node {
            max_steps: None,
            id: id.into(),
            max_steps: None,
            task: Task::Primitive(Primitive::Shell(Shell {
                command: "cat".into(),
                template: false,
                compensate: None,
                inputs: (0..inputs)
                    .map(|n| (format!("in{n}"), Default::default()))
                    .collect(),
                output: Default::default(),
                timeout_ms: None,
            })),
            position: None,
        }
    }

    fn diamond() -> Workflow {
        Workflow {
            nodes: vec![
                node("diff", 0),
                node("claude", 1),
                node("codex", 1),
                node("pi", 2),
            ],
            edges: vec![
                Edge::new("diff", "claude", "in0"),
                Edge::new("diff", "codex", "in0"),
                Edge::new("claude", "pi", "in0"),
                Edge::new("codex", "pi", "in1"),
            ],
            ..Workflow::default()
        }
    }

    #[test]
    fn compact_diamond_at_origin_and_translated_from_saved_sink() {
        for (x, y) in [(0, 0), (-920, -705)] {
            let mut graph = diamond();
            if x != 0 {
                graph.nodes[3].position = Some(Position {
                    x: x + 54,
                    y: y + 2,
                });
            }
            assert!(place_missing(&mut graph));
            assert_eq!(card_height(&graph, &graph.nodes[3]), 7);
            let expected = [(0, 3), (27, 0), (27, 7), (54, 2)];
            for (node, (dx, dy)) in graph.nodes.iter().zip(expected) {
                assert_eq!(
                    node.position,
                    Some(Position {
                        x: x + dx,
                        y: y + dy
                    })
                );
            }
        }
    }

    #[test]
    fn follow_the_moved_reviewer_when_a_step_is_added() {
        let mut graph = diamond();
        graph.nodes[0].position = Some(Position { x: -200, y: -300 });
        graph.nodes[1].position = Some(Position { x: -200, y: -260 });
        graph.nodes.push(node("report", 1));
        graph.edges.push(Edge::new("claude", "report", "in0"));
        place_missing(&mut graph);
        let report = graph.nodes[4].position.unwrap();
        assert_eq!(report.x, -200 + PITCH);
        assert!(report.y.abs_diff(-260) <= 7);
    }

    #[test]
    fn stack_inside_the_world_at_the_corner_and_skip_invalid_anchors() {
        let mut graph = diamond();
        graph.nodes[0].position = Some(Position {
            x: WORLD_LIMIT,
            y: i32::MAX,
        });
        let invalid = graph.clone();
        assert!(!place_missing(&mut graph));
        assert_eq!(graph, invalid);
        graph.nodes[0].position = Some(Position {
            x: WORLD_LIMIT,
            y: WORLD_LIMIT,
        });
        assert!(place_missing(&mut graph));
        let mut bottom = WORLD_LIMIT;
        for node in graph.nodes.iter().skip(1) {
            let p = node.position.unwrap();
            assert_eq!(p.x, WORLD_LIMIT);
            assert!(p.y + i32::from(card_height(&graph, node)) + GAP <= bottom);
            bottom = p.y;
        }
    }

    proptest! {
        #[test]
        fn extend_two_saved_cards(x in -5000..5000i32, y in -5000..5000i32, dx in -40..40i32, dy in -20..20i32) {
            let mut graph = diamond();
            graph.nodes[0].position = Some(Position {x, y});
            graph.nodes[1].position = Some(Position {x: x + dx, y: y + dy});
            let mut reordered = graph.clone();
            reordered.edges.reverse();
            place_missing(&mut graph);
            place_missing(&mut reordered);
            prop_assert_eq!(graph.nodes.as_slice(), reordered.nodes.as_slice());
            let check = graph.nodes[2].position.unwrap();
            let join = graph.nodes[3].position.unwrap();
            prop_assert_eq!(check.x, x + PITCH);
            prop_assert!(check.y.abs_diff(y) <= 11);
            prop_assert_eq!(join.x, check.x.max(x + dx) + PITCH);
            prop_assert_eq!(join.y, (check.y + y + dy).div_euclid(2) - 1);
        }

        #[test]
        fn edits_only_fill_missing_positions(
            changes in prop::collection::vec((0usize..20, 0usize..20, -60..60i32, -30..30i32, 0usize..7), 0..40)
        ) {
            let mut graph = Workflow::default();
            for (a, b, x, y, n) in changes {
                if a >= graph.nodes.len() {
                    graph.nodes.push(node(&graph.nodes.len().to_string(), n));
                } else {
                    graph.nodes[a].position = (n != 0).then_some(Position{x, y});
                }
                // Include cycles, duplicate wires, incomplete endpoints and disconnected cards.
                graph.edges.push(Edge::new(&a.to_string(), &b.to_string(), "in0"));
                let mut expected = graph.clone();
                prop_assert_eq!(place_missing(&mut graph), expected.nodes.iter().any(|n| n.position.is_none()));
                for (i, node) in expected.nodes.iter_mut().enumerate() {
                    if node.position.is_some() { continue; }
                    let new = &graph.nodes[i];
                    let p = new.position.unwrap();
                    prop_assert!(p.x.abs() <= WORLD_LIMIT && p.y.abs() <= WORLD_LIMIT);
                    for (j, other) in graph.nodes.iter().enumerate() {
                        let q = other.position.unwrap();
                        if i != j && p.x.abs_diff(q.x) < u32::from(CARD_WIDTH) {
                            prop_assert!(p.y + i32::from(card_height(&graph, new)) <= q.y ||
                                q.y + i32::from(card_height(&graph, other)) <= p.y);
                        }
                    }
                    node.position = Some(p);
                }
                prop_assert!(!place_missing(&mut graph));
                prop_assert_eq!(&graph, &expected);
            }
        }
    }
}
