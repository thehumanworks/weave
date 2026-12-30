//! A read-only projection of the graph. Card numbers stay in file order so
//! links, the node picker and the two views all refer to the same nodes.
use super::*;
use std::collections::{BTreeSet, HashMap};

const HEIGHT: i32 = 4;

type Link<'a> = (usize, &'a str);

#[derive(Default)]
struct Links<'a> {
    inputs: Vec<Link<'a>>,
    outputs: Vec<Link<'a>>,
    back: Option<Link<'a>>,
}

struct Flow<'a> {
    order: Vec<usize>,
    links: Vec<Links<'a>>,
}

impl<'a> Flow<'a> {
    fn new(graph: &'a Workflow) -> Self {
        let ids: HashMap<_, _> = graph
            .nodes
            .iter()
            .enumerate()
            .map(|(i, node)| (node.id.as_str(), i))
            .collect();
        let mut links: Vec<_> = graph.nodes.iter().map(|_| Links::default()).collect();
        for edge in &graph.edges {
            // Draft validation guarantees both endpoints. Keep named decision
            // arms, which distinguish branches that have the same upstream ID.
            let (src, port) = edge.from.split_once('.').unwrap();
            let (dest, _) = edge.to.split_once('.').unwrap();
            let (a, b) = (ids[src], ids[dest]);
            if graph.feedback(edge) {
                links[a].back = Some((b, &edge.to));
            } else {
                links[a].outputs.push((b, dest));
                links[b]
                    .inputs
                    .push((a, if port == "out" { src } else { &edge.from }));
            }
        }
        for region in &graph.loops {
            links[ids[region.end.as_str()]].back = Some((
                ids[region.start.as_str()],
                region.feedback.as_deref().unwrap_or(&region.start),
            ));
        }

        // Break ties by file order, independent of the order wires were added.
        let mut pending: Vec<_> = links.iter().map(|l| l.inputs.len()).collect();
        let mut ready: BTreeSet<_> = (0..links.len()).filter(|&i| pending[i] == 0).collect();
        let mut order = Vec::with_capacity(links.len());
        while let Some(i) = ready.pop_first() {
            order.push(i);
            for &(j, _) in &links[i].outputs {
                pending[j] -= 1;
                if pending[j] == 0 {
                    ready.insert(j);
                }
            }
        }
        Self { order, links }
    }
}

// Use short file references when full names would lose a connection. Count
// any extra wires rather than cutting a number or name in half.
fn names(links: &[Link<'_>], width: usize) -> String {
    let names = links.iter().map(|&(_, s)| s).collect::<Vec<_>>().join(", ");
    if names.len() <= width {
        return names;
    }
    let mut result = String::new();
    for (i, &(index, _)) in links.iter().enumerate() {
        let number = format!("#{}", index + 1);
        let rest = links.len() - i - 1;
        let reserve = if rest == 0 {
            0
        } else {
            format!(" +{rest}").len()
        };
        if result.len() + number.len() + reserve > width {
            result.push_str(&format!("+{}", rest + 1));
            break;
        }
        result.push_str(&number);
        if rest > 0 {
            result.push(' ');
        }
    }
    result
}

// The footer already identifies the sources. For prompts that put input
// variables on their own lines, use the following instruction as the teaser.
fn summary<'a>(node: &Node, text: &'a str) -> &'a str {
    if let Task::Primitive(p) = &node.task
        && p.agent().is_some()
        && p.is_template()
    {
        // Bound work even when the instruction itself is several MiB.
        let head = text
            .char_indices()
            .nth(512)
            .map_or(text, |(i, _)| &text[..i]);
        if let Some((_, tail)) = head.rsplit_once(".out}}")
            && tail.starts_with(['\r', '\n'])
            && !tail.trim().is_empty()
        {
            return &text[head.len() - tail.trim_start().len()..];
        }
    }
    text
}

impl Editor {
    pub(in crate::ui) fn mobile_shift(&self, delta: i32) -> Option<usize> {
        let order = Flow::new(self.graph()).order;
        let focus = order.iter().position(|&i| i == self.selected)?;
        Some(
            order[focus
                .saturating_add_signed(delta as isize)
                .min(order.len() - 1)],
        )
    }

    pub(in crate::ui) fn mobile_page(&self, v: View) -> i32 {
        let count = self.graph().nodes.len() as i32;
        let rows = i32::from(v.h);
        if count * HEIGHT <= rows {
            count
        } else {
            (rows - 1) / HEIGHT
        }
    }

    // Share the exact visible window, spacing and touch bounds with hit tests.
    fn mobile_rows(&self, v: View, order: &[usize]) -> (usize, Vec<(usize, i32)>) {
        let page = self.mobile_page(v) as usize;
        let focus = order.iter().position(|&i| i == self.selected).unwrap_or(0);
        // Keep a tapped card under the finger until selection leaves the page.
        let first = self
            .mobile_first
            .min(focus)
            .min(order.len() - page)
            .max((focus + 1).saturating_sub(page.max(1)));
        let cue = i32::from(page < order.len());
        let spare = i32::from(v.h) - cue - HEIGHT * page as i32;
        let gap = i32::from(spare >= page as i32 - 1);
        let y = v.y + cue + (spare - gap * (page as i32 - 1)) / 2;
        let rows = order[first..first + page]
            .iter()
            .enumerate()
            .map(|(slot, &i)| (i, y + slot as i32 * (HEIGHT + gap)))
            .collect();
        (first, rows)
    }

    pub(in crate::ui) fn mobile_hit(&self, v: View, screen: Point) -> Option<usize> {
        if !v.on_canvas(screen) {
            return None;
        }
        let (_, rows) = self.mobile_rows(v, &Flow::new(self.graph()).order);
        rows.into_iter()
            .find(|&(_, y)| (y..y + HEIGHT).contains(&screen.1))
            .map(|(i, _)| i)
    }

    pub(in crate::ui) fn draw_mobile(&self, g: &mut Grid, v: View) -> usize {
        let flow = Flow::new(self.graph());
        let total = flow.order.len();
        if total == 0 {
            let mid = v.y + i32::from(v.h) / 2;
            center(g, 0, mid - 1, v.w, "◆  WEAVE", bold(MINT, BG));
            center(g, 0, mid + 1, v.w, "Start with a node", bold(INK, BG));
            return 0;
        }
        let (first, rows) = self.mobile_rows(v, &flow.order);
        if rows.len() < total {
            let last = first + rows.len();
            let up = if first > 0 { "↑" } else { " " };
            let down = if last < total { "↓" } else { " " };
            let span = if rows.len() == 1 {
                last.to_string()
            } else {
                format!("{}–{last}", first + 1)
            };
            center(
                g,
                0,
                v.y,
                v.w,
                &format!("{up}  {span} of {total}  {down}"),
                bold(SKY, BG),
            );
        }
        for (slot, &(i, y)) in rows.iter().enumerate() {
            let links = &flow.links[i];
            self.mobile_card(g, v.w, y, i, links);
            if let Some(&(next, top)) = rows.get(slot + 1)
                && top > y + HEIGHT
                && links.outputs.iter().any(|&(j, _)| j == next)
            {
                g.text(3, y + HEIGHT, 1, "↓", bold(SKY, BG));
            }
        }
        first
    }

    fn mobile_card(&self, g: &mut Grid, w: u16, y: i32, i: usize, links: &Links<'_>) {
        let node = &self.graph().nodes[i];
        let selected = i == self.selected;
        let bg = if selected { ACTIVE } else { CARD };
        let rim = style(if selected { MINT } else { BORDER }, bg);
        let line = "─".repeat(usize::from(w - 2));
        g.fill(0, y, w, HEIGHT as u16, style(INK, bg));
        g.text(0, y, w, &format!("╭{line}╮"), rim);
        g.text(0, y + 3, w, &format!("╰{line}╯"), rim);
        for row in [y + 1, y + 2] {
            g.text(0, row, 1, "│", rim);
            g.text(i32::from(w) - 1, row, 1, "│", rim);
        }
        let badge = format!(" #{} ", i + 1);
        g.text(
            2,
            y,
            6,
            &badge,
            if selected {
                bold(BG, MINT)
            } else {
                style(MUTED, bg)
            },
        );
        if let Some((number, region)) = self.counted_loop(&node.id) {
            let width = usize::from(w) - badge.len() - 6;
            let tag = format!(" {} ", loop_tag(node, number, region, width));
            g.text(
                i32::from(w) - 2 - tag.len() as i32,
                y,
                w,
                &tag,
                bold(SKY, bg),
            );
        }
        let inner = w - 4;
        let kind = kind(node);
        let suffix = node.id != kind && node.id.len() + kind.len() < usize::from(inner);
        g.text(
            2,
            y + 1,
            inner,
            &preview(&node.id, inner),
            bold(if suffix { INK } else { accent(node) }, bg),
        );
        if suffix {
            g.text(
                i32::from(w) - 2 - kind.len() as i32,
                y + 1,
                inner,
                kind,
                style(accent(node), bg),
            );
        }
        let label = self.live.label(&node.id);
        let desc = if label == "ready" {
            card_desc(node)
        } else if let Some(round) = self.live.iteration(&node.id) {
            Cow::Owned(format!("{label} · @{round}"))
        } else {
            Cow::Borrowed(label)
        };
        g.text(
            2,
            y + 2,
            inner,
            &preview(summary(node, &desc), inner),
            style(state_color(label), bg),
        );

        let mut room = usize::from(w) - 2;
        if let Some(back) = links.back {
            let target = if back.1.len() <= room - 12 {
                back.1.to_owned()
            } else {
                names(&[(back.0, &self.graph().nodes[back.0].id)], room - 12)
            };
            let tag = format!(" ↶ {target} ");
            room -= tag.width();
            g.text(1 + room as i32, y + 3, w, &tag, bold(GOLD, bg));
        }
        let (arrow, wires) = if links.inputs.is_empty() {
            ("→", &links.outputs)
        } else {
            ("←", &links.inputs)
        };
        if !wires.is_empty() {
            let text = format!(" {arrow} {} ", names(wires, room - 4));
            g.text(1, y + 3, room as u16, &text, style(SKY, bg));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use weave::engine::{Record, State};

    fn editor(data: &[u8]) -> Editor {
        let graph = weave::document::parse(data).unwrap();
        Editor::load(Document::create(Path::new("unused.json"), graph), 1).unwrap()
    }

    fn view(cols: u16, rows: u16) -> View {
        View::new(Size {
            cols,
            rows,
            pixel_width: 0,
            pixel_height: 0,
        })
    }

    fn render(e: &Editor, v: View) -> String {
        let mut frame = Grid::new(v.cols, v.rows, style(INK, BG));
        e.draw_mobile(&mut frame, v);
        let mut bytes = Vec::new();
        frame.write(None, &mut bytes);
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn loop_cards_and_taps_follow_forward_edges_without_moving_nodes() {
        let mut e = editor(include_bytes!("../../../examples/repeat.json"));
        let v = view(38, 20);
        let screen = render(&e, v);
        for text in [
            "draft",
            "review",
            "publish",
            "L1 start +2",
            "L1 end +2",
            "← draft",
            "↶ draft.loop",
            "← review",
        ] {
            assert!(screen.contains(text), "{text}");
        }
        assert_eq!(e.mobile_page(v), 3);
        for x in [0, 19, 37] {
            let hits: Vec<_> = (0..20).filter_map(|y| e.mobile_hit(v, (x, y))).collect();
            assert_eq!(hits, [0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2]);
        }
        let v = view(22, 9);
        e.selected = 1;
        e.live.records.insert(
            "review/@2".into(),
            Record {
                state: State::Running,
                ..Record::default()
            },
        );
        let screen = render(&e, v);
        for text in ["↑  2 of 3  ↓", "L1 end +2", "running · @2", "↶ draft"] {
            assert!(screen.contains(text), "{text}");
        }
        assert_eq!(e.mobile_hit(v, (2, v.y)), None);
        assert_eq!(e.mobile_hit(v, (21, v.y + 4)), Some(1));
        assert_eq!(e.mobile_hit(v, (22, v.y + 4)), None);
        assert!(!e.dirty());
    }

    #[test]
    fn branches_keep_their_decision_arms_and_unrelated_cards_have_no_arrow() {
        let mut e = editor(include_bytes!("../../../examples/decision.json"));
        let screen = render(&e, view(38, 48));
        assert!(screen.contains("← route.docs"));
        assert!(screen.contains("← route.testing"));
        assert!(screen.contains("← draft, tests, versions, human"));
        assert_eq!(screen.matches('↓').count(), 4);
        e.doc.workflow.nodes.reverse();
        assert_eq!(e.mobile_shift(-1), Some(1));
        assert_eq!(e.mobile_shift(i32::MIN), Some(7));
        assert_eq!(e.mobile_shift(i32::MAX), Some(0));
        let v = view(22, 9);
        assert_eq!(e.mobile_hit(v, (0, v.y + 1)), Some(0));
    }

    #[test]
    fn template_and_large_fan_in_leave_the_card_readable() {
        let e = editor(br#"{"version":1,"nodes":[
            {"id":"ask","task":{"kind":"codex","prompt":"{{a.out}}\n\nReview this change","template":true,"inputs":{"a":"text"}}}
        ],"edges":[]}"#);
        assert!(render(&e, view(22, 9)).contains("Review this change"));
        let inputs = [(255, "long_source"); 16];
        assert_eq!(names(&inputs, 13), "#256 #256 +14");
        assert_eq!(names(&inputs, 4), "+16");
    }

    #[test]
    fn empty_graph_has_no_targets() {
        let e = editor(br#"{"version":1,"nodes":[],"edges":[]}"#);
        let v = view(22, 9);
        assert!(render(&e, v).contains("Start with a node"));
        assert_eq!(e.mobile_hit(v, (3, 3)), None);
        assert_eq!(e.mobile_shift(1), None);
        assert_eq!(e.mobile_page(v), 0);
    }

    #[test]
    fn guarded_feedback_is_not_a_forward_dependency() {
        let e = editor(include_bytes!("../../../examples/loop.json"));
        assert_eq!(Flow::new(e.graph()).order, [0, 1, 2, 3, 4, 5]);
        let screen = render(&e, view(38, 40));
        assert!(screen.contains("↶ round.again"));
        assert!(screen.contains("← decide.true"));
    }
}
