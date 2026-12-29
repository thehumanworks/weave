//! Cell coordinates shared by the text and pixel renderers.
use std::collections::BTreeMap;
use weave::pixels::{Card, Wire};

type Point = (i32, i32);

#[derive(Default)]
pub struct Router {
    columns: BTreeMap<i32, Vec<Leg>>,
}

struct Leg {
    source: Point,
    top: i32,
    bottom: i32,
}

fn verticals(path: &[Point]) -> impl Iterator<Item = (i32, Leg)> + '_ {
    path.windows(2).filter_map(|pair| {
        let ((x, y), (u, v)) = (pair[0], pair[1]);
        (x == u && y != v).then(|| {
            (
                x,
                Leg {
                    source: path[0],
                    top: y.min(v),
                    bottom: y.max(v),
                },
            )
        })
    })
}

impl Router {
    pub fn route(&mut self, from: Point, to: Point, cards: &[Card]) -> Vec<Point> {
        let path = self.path(from, to, cards);
        for (x, leg) in verticals(&path) {
            self.columns.entry(x).or_default().push(leg);
        }
        path
    }

    fn path(&self, from: Point, to: Point, cards: &[Card]) -> Vec<Point> {
        let (x, y) = from;
        let (u, v) = to;
        let gap = u.saturating_sub(x);
        if gap == 1 && y == v {
            return vec![from, to];
        }
        // Keep fan-out on a common trunk. Try shorter stubs if obstructed
        // or if a different output would look connected to this one.
        let reach = if gap >= 2 { 3.min(gap / 2) } else { 3 };
        let mut fallback = None;
        for offset in (1..=reach).rev() {
            let a = x.saturating_add(offset);
            let b = u.saturating_sub(offset);
            let Some(row) = corridor(from, to, a, b, cards) else {
                continue;
            };
            if y == v && row == y {
                return vec![from, to];
            }
            let path = if row == v || row == y || a == b {
                let trunk = if row == y { b } else { a };
                vec![from, (trunk, y), (trunk, v), to]
            } else {
                vec![from, (a, y), (a, row), (b, row), (b, v), to]
            };
            let shared = verticals(&path).any(|(col, leg)| {
                self.columns.get(&col).is_some_and(|others| {
                    others
                        .iter()
                        .any(|o| o.source != from && o.top <= leg.bottom && leg.top <= o.bottom)
                })
            });
            if !shared {
                return path;
            }
            fallback.get_or_insert(path);
        }
        if let Some(path) = fallback {
            return path;
        }
        // Overlapping cards can leave no clear exit. Keep the wire behind them.
        let a = x.saturating_add(reach);
        if gap >= 2 {
            return vec![from, (a, y), (a, v), to];
        }
        let b = u.saturating_sub(reach);
        let row = y.min(v).saturating_sub(3);
        vec![from, (a, y), (a, row), (b, row), (b, v), to]
    }
}

// Each obstacle rules out rows for the horizontal crossing. On a vertical
// leg it also rules out every row beyond it, as seen from that port.
fn corridor((x, y): Point, (u, v): Point, a: i32, b: i32, cards: &[Card]) -> Option<i32> {
    let (mut top, mut bottom) = (i32::MIN, i32::MAX);
    let mut blocked = Vec::new();
    if a > b {
        blocked.extend([(y, y), (v, v)]);
    }
    for c in cards {
        let right = c.x.saturating_add(i32::from(c.w) - 1);
        let end = c.y.saturating_add(i32::from(c.h) - 1);
        if (c.y..=end).contains(&y) && c.x <= a && right > x
            || (c.y..=end).contains(&v) && right >= b && c.x < u
        {
            return None;
        }
        if c.x > a.max(b) || right < a.min(b) {
            continue;
        }
        blocked.push((c.y, end));
        for (column, port) in [(a, y), (b, v)] {
            if (c.x..=right).contains(&column) {
                if end < port {
                    top = top.max(end + 1);
                } else if c.y > port {
                    bottom = bottom.min(c.y - 1);
                }
            }
        }
    }
    if top > bottom {
        return None;
    }
    blocked.sort_unstable();
    let open =
        |r| (top..=bottom).contains(&r) && !blocked.iter().any(|&(lo, hi)| lo <= r && r <= hi);
    if let Some(row) = [v, y].into_iter().find(|&r| open(r)) {
        return Some(row);
    }
    let mid = y.midpoint(v).clamp(top, bottom);
    let (mut up, mut down) = (mid, mid);
    for &(lo, hi) in &blocked {
        if lo <= down && down <= hi {
            down = hi.saturating_add(1);
        }
    }
    for &(lo, hi) in blocked.iter().rev() {
        if lo <= up && up <= hi {
            up = lo.saturating_sub(1);
        }
    }
    [down, up]
        .into_iter()
        .filter(|&r| open(r))
        .min_by_key(|r| r.abs_diff(mid))
}

pub fn lines(wires: &[Wire], cols: u16, rows: u16) -> Vec<(i32, i32, char, u32)> {
    // Index by occupied directions: left, right, up, down.
    const GLYPH: [char; 16] = [
        ' ', '╴', '╶', '─', '╵', '┘', '└', '┴', '╷', '┐', '┌', '┬', '│', '┤', '├', '┼',
    ];
    let mut cells = BTreeMap::<_, (usize, u32, bool)>::new();
    for wire in wires {
        for pair in wire.points.windows(2) {
            let (x, y) = pair[0].min(pair[1]);
            let (u, v) = pair[0].max(pair[1]);
            if (x == u) == (y == v) || u < 0 || x >= i32::from(cols) {
                continue;
            }
            // Clip the iteration, keeping connections to off-screen neighbours.
            for row in y.max(0)..=v.min(i32::from(rows) - 1) {
                for col in x.max(0)..=u.min(i32::from(cols) - 1) {
                    let (bits, color, _) = cells.entry((col, row)).or_default();
                    *color = wire.color;
                    *bits |= usize::from(col > x)
                        | usize::from(col < u) << 1
                        | usize::from(row > y) << 2
                        | usize::from(row < v) << 3;
                }
            }
        }
        if let [.., (x, y), (u, v)] = wire.points.as_slice()
            && y == v
            && *x < u.saturating_sub(1)
            && let Some((_, _, arrow)) = cells.get_mut(&(u - 1, *v))
        {
            *arrow = true;
        }
    }
    cells
        .into_iter()
        .map(|((x, y), (bits, color, arrow))| {
            let ch = if arrow && bits == 3 {
                '→'
            } else {
                GLYPH[bits]
            };
            (x, y, ch, color)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverse_and_blocked_crossings_clear_the_cards() {
        let cards = [-20, 0, 20].map(|x| Card {
            x,
            y: -2,
            w: 6,
            h: 5,
            ..Card::default()
        });
        for (from, to) in [((-15, 0), (20, 0)), ((25, 0), (-20, 0))] {
            let path = Router::default().route(from, to, &cards);
            assert_eq!((path[0], path[5]), (from, to));
            assert!(path[1].0 > from.0 && path[4].0 < to.0);
            assert_eq!(path[2].1.abs(), 3);
            for p in path.windows(2) {
                assert_ne!(p[0].0 == p[1].0, p[0].1 == p[1].1);
            }
        }
    }

    #[test]
    fn shared_trunk_keeps_junction_and_arrows() {
        let mut router = Router::default();
        let branches = [0, 4].map(|y| Wire {
            points: router.route((0, 2), (6, y), &[]),
            color: 42,
        });
        let cells = lines(&branches, 7, 5);
        assert!(cells.contains(&(3, 2, '┤', 42)));
        assert!(cells.contains(&(3, 0, '┌', 42)));
        assert_eq!(cells.iter().filter(|c| c.2 == '→').count(), 2);
    }

    #[test]
    fn clips_before_walking_segments() {
        let wires = [
            vec![(i32::MIN, 0), (i32::MAX, 0)],
            vec![(0, i32::MAX), (0, i32::MIN)],
        ]
        .map(|points| Wire { points, color: 1 });
        assert_eq!(lines(&wires, 1, 1), [(0, 0, '┼', 1)]);
        assert!(lines(&wires, 0, 0).is_empty());
    }
}
