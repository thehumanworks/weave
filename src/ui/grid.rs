//! A frame of styled terminal cells. Only multi-scalar graphemes need storage
//! outside the flat cell array.
use std::{collections::HashMap, io::Write};

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Style {
    pub fg: u32,
    pub bg: u32,
    pub bold: bool,
}

impl Style {
    fn write(self, out: &mut Vec<u8>) {
        let Self { fg, bg, bold } = self;
        write!(
            out,
            "\x1b[0;{}38;2;{};{};{};48;2;{};{};{}m",
            if bold { "1;" } else { "" },
            (fg >> 16) as u8,
            (fg >> 8) as u8,
            fg as u8,
            (bg >> 16) as u8,
            (bg >> 8) as u8,
            bg as u8,
        )
        .unwrap();
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Glyph {
    Single(char),
    Cluster,
    Tail,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Cell {
    glyph: Glyph,
    style: Style,
}

pub struct Grid {
    cols: usize,
    rows: usize,
    cells: Vec<Cell>,
    clusters: HashMap<usize, Box<str>>,
}

impl Grid {
    pub fn new(cols: u16, rows: u16, style: Style) -> Self {
        let (cols, rows) = (cols as usize, rows as usize);
        let blank = Cell {
            glyph: Glyph::Single(' '),
            style,
        };
        Self {
            cols,
            rows,
            cells: vec![blank; cols * rows],
            clusters: HashMap::new(),
        }
    }

    // When a boundary cuts through a glyph, blank its exposed cells while
    // preserving the background outside the write.
    fn span(&mut self, start: usize, end: usize) -> &mut [Cell] {
        let mut left = start;
        while self.cells[left].glyph == Glyph::Tail {
            left -= 1;
        }
        for c in &mut self.cells[left..start] {
            c.glyph = Glyph::Single(' ');
        }
        for c in &mut self.cells[end..] {
            if c.glyph != Glyph::Tail {
                break;
            }
            c.glyph = Glyph::Single(' ');
        }
        &mut self.cells[start..end]
    }

    pub fn fill(&mut self, x: i32, y: i32, w: u16, h: u16, style: Style) {
        let left = x.max(0);
        let right = x.saturating_add(w.into()).min(self.cols as i32);
        if left >= right {
            return;
        }
        for row in y.max(0)..y.saturating_add(h.into()).min(self.rows as i32) {
            let base = row as usize * self.cols;
            let start = base + left as usize;
            let end = base + right as usize;
            self.span(start, end).fill(Cell {
                glyph: Glyph::Single(' '),
                style,
            });
        }
    }

    pub fn text(&mut self, mut x: i32, y: i32, width: u16, text: &str, style: Style) {
        let right = x.saturating_add(width.into()).min(self.cols as i32);
        if y as usize >= self.rows || right <= x.max(0) {
            return;
        }
        for g in text.graphemes(true) {
            let g = if g.chars().any(char::is_control) {
                " "
            } else {
                g
            };
            let width = g.width();
            if width > (right - x) as usize {
                break;
            }
            if x >= 0 && width > 0 {
                let i = y as usize * self.cols + x as usize;
                let ch = g.chars().next().unwrap();
                let glyph = if g.len() == ch.len_utf8() {
                    Glyph::Single(ch)
                } else {
                    self.clusters.insert(i, g.into());
                    Glyph::Cluster
                };
                let cells = self.span(i, i + width);
                cells[0] = Cell { glyph, style };
                cells[1..].fill(Cell {
                    glyph: Glyph::Tail,
                    style,
                });
            }
            x += width as i32;
            if x == right {
                break;
            }
        }
    }

    pub fn write(&self, prev: Option<&Grid>, out: &mut Vec<u8>) {
        let prev = prev.filter(|p| p.cols == self.cols && p.rows == self.rows);
        let mut style = None;
        let mut adjacent = false;
        let mut repaint_until = 0;
        for (i, &cell) in self.cells.iter().enumerate() {
            if cell.glyph == Glyph::Tail {
                continue;
            }
            if i >= repaint_until
                && prev.is_some_and(|p| {
                    p.cells[i] == cell
                        && (cell.glyph != Glyph::Cluster || p.clusters[&i] == self.clusters[&i])
                })
            {
                adjacent = false;
                continue;
            }
            if !adjacent || i % self.cols == 0 {
                write!(out, "\x1b[{};{}H", i / self.cols + 1, i % self.cols + 1).unwrap();
            }
            if style != Some(cell.style) {
                cell.style.write(out);
                style = Some(cell.style);
            }
            match cell.glyph {
                Glyph::Single(ch) => out.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes()),
                Glyph::Cluster => {
                    let cluster = &self.clusters[&i];
                    let width = cluster.width();
                    if width > 1 {
                        // A narrower rendering leaves stale cells. A wider one
                        // can overwrite unchanged text. Erase the reserved
                        // span without moving, then repaint through row end.
                        write!(out, "\x1b[{width}X").unwrap();
                        repaint_until = i + (self.cols - i % self.cols);
                    }
                    out.extend_from_slice(cluster.as_bytes());
                }
                Glyph::Tail => unreachable!(),
            }
            // Terminals can disagree on the advance of a joined emoji or
            // variation sequence. Anchor the next glyph to its actual cell.
            adjacent = cell.glyph != Glyph::Cluster;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: Style = Style {
        fg: 0x010203,
        bg: 0x040506,
        bold: false,
    };
    const SGR: &str = "\x1b[0;38;2;1;2;3;48;2;4;5;6m";

    fn render(frame: &Grid, prev: Option<&Grid>) -> String {
        let mut out = Vec::new();
        frame.write(prev, &mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn clips_whole_graphemes_and_suppresses_controls() {
        let mut g = Grid::new(7, 2, BASE);
        g.text(-1, 0, 7, "界e\u{301}👩‍💻Z界", BASE);
        g.text(0, 1, 7, "\x1b[2J\u{9b}\t\n", BASE);
        assert_eq!(
            render(&g, None),
            format!("\x1b[1;1H{SGR} e\u{301}\x1b[1;3H\x1b[2X👩‍💻\x1b[1;5HZ  \x1b[2;1H [2J   ")
        );
    }

    #[test]
    fn changed_wide_cluster_repairs_its_row_only() {
        let mut old = Grid::new(6, 2, BASE);
        old.text(0, 0, 6, "ZZnext", BASE);
        let mut g = Grid::new(6, 2, BASE);
        g.text(0, 0, 6, "🇿🇦next", BASE);
        assert_eq!(
            render(&g, Some(&old)),
            format!("\x1b[1;1H{SGR}\x1b[2X🇿🇦\x1b[1;3Hnext")
        );
        assert_eq!(render(&g, Some(&g)), "");
    }

    #[test]
    fn overlapping_writes_clear_both_halves_but_keep_neighbors() {
        let mut g = Grid::new(7, 1, BASE);
        g.text(0, 0, 7, "界誌本!", BASE);
        g.text(1, 0, 1, "a", BASE);
        g.fill(4, -1, 1, 2, BASE);
        assert_eq!(render(&g, None), format!("\x1b[1;1H{SGR} a誌  !"));
    }

    #[test]
    fn diff_skips_unchanged_cells_and_checks_cluster_contents_and_style() {
        let mut old = Grid::new(5, 1, BASE);
        old.text(0, 0, 5, "e\u{301}xy界", BASE);
        let mut g = Grid::new(5, 1, BASE);
        g.text(0, 0, 5, "e\u{300}xy界", BASE);
        g.text(2, 0, 1, "y", Style { bold: true, ..BASE });
        assert_eq!(render(&g, Some(&g)), "");
        assert_eq!(
            render(&g, Some(&old)),
            format!("\x1b[1;1H{SGR}e\u{300}\x1b[1;3H\x1b[0;1;38;2;1;2;3;48;2;4;5;6my")
        );
    }

    #[test]
    fn resize_repaints_and_empty_grid_is_silent() {
        let old = Grid::new(2, 1, BASE);
        let mut g = Grid::new(1, 2, BASE);
        g.fill(i32::MAX, 0, 1, 1, BASE);
        g.text(0, i32::MIN, 1, "x", BASE);
        assert_eq!(render(&g, Some(&old)), format!("\x1b[1;1H{SGR} \x1b[2;1H "));
        assert_eq!(render(&Grid::new(0, 1, BASE), None), "");
    }
}
