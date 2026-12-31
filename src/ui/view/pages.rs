//! Sparse positions for one immutable inspector. Store offsets, never cloned
//! lines. A sparse index keeps a million short lines cheap, even when the
//! output consists entirely of blank lines.
use super::*;

const STRIDE: usize = 128;

#[derive(Default)]
pub(in crate::ui) struct Pages {
    pub(super) literal: bool,
    size: (u16, u16),
    seen: usize,
    offsets: Vec<(usize, usize)>,
}

impl Pages {
    pub(super) fn draw(
        &mut self,
        grid: &mut Grid,
        (x, y, width, height): (i32, i32, u16, u16),
        bg: u32,
        scroll: usize,
        blocks: &[(u32, Cow<'_, str>)],
    ) -> usize {
        let h = height as usize;
        if self.size != (width, height) {
            *self = Self {
                size: (width, height),
                literal: self.literal,
                ..Self::default()
            };
        }
        // Leave space for a full last page even if the user requests a
        // position past EOF. A short document may fit entirely on one page.
        let page = scroll.min(self.seen.saturating_sub(h)) / STRIDE;
        let (block, mut offset) = self.offsets.get(page).copied().unwrap_or_default();
        let mut count = page * STRIDE;
        let mut rows = VecDeque::new();
        'blocks: for (i, (fg, text)) in blocks.iter().enumerate().skip(block) {
            for raw in text[offset..].split_inclusive('\n') {
                let line = raw
                    .strip_suffix('\n')
                    .map_or(raw, |s| s.strip_suffix('\r').unwrap_or(s));
                let end = offset + line.len();
                offset += raw.len();
                let mut remaining = line;
                loop {
                    if count.is_multiple_of(STRIDE) && count / STRIDE == self.offsets.len() {
                        self.offsets.push((i, end - remaining.len()));
                    }
                    let (row, tail) = if self.literal {
                        let (head, rest) = split_label(remaining, width);
                        // Keep ordinary spaces with the next visible word.
                        // A full row of spaces must still make progress.
                        let prefix = head.trim_end_matches(' ');
                        if !prefix.is_empty() && !rest.is_empty() {
                            remaining.split_at(prefix.len())
                        } else {
                            (head, rest)
                        }
                    } else {
                        paragraph_row(remaining, width)
                    };
                    if row.is_empty() && !tail.is_empty() {
                        break;
                    }
                    rows.push_back((*fg, row));
                    count += 1;
                    if rows.len() > h {
                        rows.pop_front();
                    }
                    if count >= scroll.saturating_add(h) {
                        break 'blocks;
                    }
                    if tail.is_empty() {
                        break;
                    }
                    remaining = tail;
                }
            }
            offset = 0;
        }
        self.seen = self.seen.max(count);
        for (row, (fg, line)) in rows.into_iter().enumerate() {
            let y = y + row as i32;
            grid.text(x, y, width, line, style(fg, bg));
            // On machine-readable reviews a wrapped space can look just
            // like the empty space beyond the line. Mark each trailing cell.
            if self.literal && line.ends_with(' ') {
                let content = line.trim_end_matches(' ');
                let n = line.len() - content.len();
                grid.text(
                    x + content.width() as i32,
                    y,
                    n as u16,
                    &"␠".repeat(n),
                    style(DETAIL, bg),
                );
            }
        }
        count.saturating_sub(h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_seeks_match_full_scan_across_wrapped_blocks_and_resize() {
        let blocks = [
            (DETAIL, "Title".into()),
            (INK, "\n".repeat(135).into()),
            (
                WARNING,
                "    word   wrapped around\r\nmulti 🧵界e\u{301}\n\n"
                    .repeat(186)
                    .into(),
            ),
            (ACCENT, "0123456789".repeat(2000).into()),
            (DETAIL, "last line\n".into()),
        ];
        let mut index = Pages::default();
        for (w, h) in [(20, 5), (34, 15), (120, 30), (20, 5)] {
            let mut last: usize = 0;
            for &n in &[
                0,
                17,
                127,
                128,
                790,
                usize::MAX,
                340,
                108,
                1,
                4033,
                800,
                128,
                511,
            ] {
                for seek in [n, last.saturating_sub(1)] {
                    let render = |p: &mut Pages| {
                        let mut grid = Grid::new(w, h, style(INK, BG));
                        let at = p.draw(&mut grid, (0, 0, w, h), BG, seek, &blocks);
                        let mut bytes = Vec::new();
                        grid.write(None, &mut bytes);
                        (at, bytes)
                    };
                    let want = render(&mut Pages::default());
                    let got = render(&mut index);
                    assert_eq!(got.0, want.0);
                    assert!(got.1 == want.1, "different frame at {seek} ({w}x{h})");
                    last = got.0;
                }
            }
            assert_eq!(index.offsets.len(), index.seen.div_ceil(STRIDE));
        }
    }
}
