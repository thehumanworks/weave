//! An insertion point is a byte offset on a grapheme boundary. Screen
//! coordinates are derived on demand so resizing never changes the text.
use std::{collections::VecDeque, ops::Range};

use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};
use unicode_width::UnicodeWidthStr;
use weave::terminal::Key;

pub struct Input {
    value: String,
    cursor: usize,
    column: Option<usize>,
    pub inserted_variable: bool,
}

impl Input {
    pub fn new(value: String) -> Self {
        Self {
            cursor: value.len(),
            value,
            column: None,
            inserted_variable: false,
        }
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn paste(&mut self, text: &str) {
        self.insert(&text.replace("\r\n", "\n"));
    }

    pub fn insert(&mut self, text: &str) {
        self.replace(self.cursor..self.cursor, text);
    }

    // Shell inputs always lead the command, even when the caret is in a filter.
    pub fn insert_stream(&mut self, token: &str) {
        let mut tail = self.value.as_str();
        while let Some((_, rest)) = tail
            .trim_start()
            .strip_prefix("{{")
            .and_then(|s| s.split_once(".out}}"))
        {
            tail = rest;
        }
        let end = self.value.len() - tail.len();
        if end > 0 {
            self.replace(end..end, &format!(" {token}"));
        } else if let Some(rest) = tail.strip_prefix("cat")
            && (rest.trim().is_empty() || rest.trim_start().starts_with(['>', '|']))
        {
            self.replace(0..3, token);
        } else if tail.trim().is_empty() {
            self.replace(0..tail.len(), token);
        } else if tail.trim_start().starts_with(['>', '|']) {
            self.replace(0..0, &format!("{token} "));
        } else {
            self.replace(0..0, &format!("{token} | "));
        }
    }

    fn replace(&mut self, range: Range<usize>, text: &str) {
        self.column = None;
        self.cursor = range.start + text.len();
        self.value.replace_range(range, text);
        // An edit can join its neighbours into one cluster, e.g. via a ZWJ.
        let mut pos = GraphemeCursor::new(self.cursor, self.value.len(), true);
        if !pos.is_boundary(&self.value, 0).unwrap() {
            self.cursor = pos.next_boundary(&self.value, 0).unwrap().unwrap();
        }
    }

    pub fn key(&mut self, key: Key, width: u16) {
        let at = self.cursor;
        let column = self.column.take();
        match key {
            Key::Char(c) => self.replace(at..at, c.encode_utf8(&mut [0; 4])),
            Key::Ctrl('n') => self.replace(at..at, "\n"),
            Key::Ctrl('u') => self.replace(0..self.value.len(), ""),
            Key::Home | Key::Ctrl('a') => {
                self.cursor = self.value[..at].rfind('\n').map_or(0, |i| i + 1);
            }
            Key::End | Key::Ctrl('e') => {
                let rest = &self.value[at..];
                self.cursor = rest.split_once('\n').map_or(self.value.len(), |(line, _)| {
                    at + line.strip_suffix('\r').unwrap_or(line).len()
                });
            }
            Key::Left | Key::Right | Key::Backspace | Key::Delete => {
                let mut pos = GraphemeCursor::new(at, self.value.len(), true);
                let neighbour = match key {
                    Key::Left | Key::Backspace => pos.prev_boundary(&self.value, 0),
                    _ => pos.next_boundary(&self.value, 0),
                };
                let Some(i) = neighbour.unwrap() else { return };
                if matches!(key, Key::Left | Key::Right) {
                    self.cursor = i;
                } else {
                    self.replace(at.min(i)..at.max(i), "");
                }
            }
            Key::Up | Key::Down => {
                let (rows, x, y) = self.window(width, 3);
                let goal = column.unwrap_or(x);
                if let Some(target) = y
                    .checked_add_signed(if key == Key::Up { -1 } else { 1 })
                    .and_then(|i| rows.get(i))
                {
                    self.cursor = target.position(goal);
                }
                self.column = Some(goal);
            }
            _ => {}
        }
    }

    pub fn rows(&self, width: u16, height: u16) -> (Vec<&str>, u16, u16) {
        if width == 0 || height == 0 {
            return (Vec::new(), 0, 0);
        }
        let (rows, x, y) = self.window(width, height as usize);
        (
            rows.into_iter().map(|row| row.text).collect(),
            x as u16,
            y as u16,
        )
    }

    fn window(&self, width: u16, height: usize) -> (VecDeque<Row<'_>>, usize, usize) {
        // No earlier hard line can be visible. Keep only a screenful even
        // when a single pasted line spans thousands of rows.
        let mut start = self.value[..self.cursor]
            .rmatch_indices('\n')
            .nth(height - 1)
            .map_or(0, |(i, _)| i + 1);
        let mut rows = VecDeque::new();
        loop {
            let row = Row::next(&self.value, start, width.max(1) as usize);
            if rows.len() == height {
                rows.pop_front();
            }
            let next = row.next;
            rows.push_back(row);
            let Some(next) = next else { break };
            if rows.len() == height && rows[height / 2].next.is_none_or(|i| i > self.cursor) {
                break;
            }
            start = next;
        }
        let y = rows
            .iter()
            .rposition(|row| row.start <= self.cursor)
            .unwrap();
        let x = self.value[rows[y].start..self.cursor]
            .graphemes(true)
            .map(cells)
            .sum();
        (rows, x, y)
    }
}

// As in Grid::text, controls occupy one blank cell.
fn cells(g: &str) -> usize {
    if g.chars().any(char::is_control) {
        1
    } else {
        g.width()
    }
}

struct Row<'a> {
    start: usize,
    text: &'a str,
    next: Option<usize>,
}

impl<'a> Row<'a> {
    fn next(value: &'a str, start: usize, width: usize) -> Self {
        let rest = &value[start..];
        let row = |end, skip| Self {
            start,
            text: &rest[..end],
            next: Some(start + end + skip),
        };
        let mut x = 0;
        for (i, g) in rest.grapheme_indices(true) {
            if g.ends_with('\n') {
                return row(i, g.len());
            }
            x += cells(g);
            if x > width && i > 0 {
                return row(i, 0);
            }
            if x >= width {
                return row(i + g.len(), 0);
            }
        }
        Self {
            start,
            text: rest,
            next: None,
        }
    }

    fn position(&self, column: usize) -> usize {
        let mut x = 0;
        for (i, g) in self.text.grapheme_indices(true) {
            x += cells(g);
            // On a soft wrap the end belongs to the following row.
            if x > column || self.next == Some(self.start + i + g.len()) {
                return self.start + i;
            }
        }
        self.start + self.text.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Key::*;

    #[test]
    fn stream_selection_keeps_redirects_and_filter_text() {
        for (command, expected) in [
            ("", "{{a.out}}"),
            ("cat", "{{a.out}}"),
            ("cat >> log", "{{a.out}} >> log"),
            ("> log", "{{a.out}} > log"),
            ("sort > out", "{{a.out}} | sort > out"),
            ("{{b.out}} | sort", "{{b.out}} {{a.out}} | sort"),
            (
                "{{b.out}} {{a.out}} >> file",
                "{{b.out}} {{a.out}} {{a.out}} >> file",
            ),
        ] {
            let mut input = Input::new(command.into());
            input.insert_stream("{{a.out}}");
            assert_eq!(input.value(), expected);
        }
    }

    #[test]
    fn edits_whole_clusters_even_when_an_insertion_joins_neighbours() {
        let mut input = Input::new("e\u{301}👩💻".into());
        input.key(Left, 8);
        input.key(Char('\u{200d}'), 8);
        assert_eq!(input.rows(8, 1), (vec!["e\u{301}👩‍💻"], 3, 0));
        input.key(Backspace, 8);
        input.key(Left, 8);
        input.key(Delete, 8);
        assert_eq!(input.value(), "");
    }

    #[test]
    fn paste_and_line_edits_preserve_indentation_and_blank_lines() {
        let mut input = Input::new("a".into());
        input.paste("\r\n\r\n\tb");
        assert_eq!(input.rows(4, 3), (vec!["a", "", "\tb"], 2, 2));
        for key in [
            Home,
            Backspace,
            Ctrl('e'),
            Ctrl('n'),
            Char('c'),
            Ctrl('a'),
            Left,
            End,
            Char('!'),
        ] {
            input.key(key, 4);
        }
        assert_eq!(input.value(), "a\n\tb!\nc");
        input.key(Ctrl('u'), 4);
        assert_eq!(input.rows(4, 1), (vec![""], 0, 0));
    }

    #[test]
    fn vertical_motion_preserves_column_across_short_and_wrapped_rows() {
        let mut input = Input::new("abcd界x\nz\n123".into());
        assert_eq!(input.rows(4, 2), (vec!["z", "123"], 3, 1));
        input.key(Up, 4);
        assert_eq!(input.rows(4, 3), (vec!["界x", "z", "123"], 1, 1));
        input.key(Up, 4);
        assert_eq!(input.rows(4, 1), (vec!["界x"], 3, 0));
        input.key(Up, 4);
        assert_eq!(input.rows(4, 1), (vec!["abcd"], 3, 0));
        input.key(Down, 4);
        input.key(Left, 4);
        input.key(Down, 4);
        input.key(Down, 4);
        assert_eq!(input.rows(4, 1), (vec!["123"], 2, 0));
    }

    #[test]
    fn exact_fit_and_wide_glyphs_keep_the_caret_in_bounds_after_resize() {
        let mut input = Input::new("abc界".into());
        assert_eq!(input.rows(5, 2), (vec!["abc界", ""], 0, 1));
        assert_eq!(input.rows(4, 2), (vec!["abc", "界"], 2, 1));
        input.key(Left, 4);
        assert_eq!(input.rows(4, 2), (vec!["abc", "界"], 0, 1));
        assert_eq!(input.rows(1, 1), (vec!["界"], 0, 0));
        assert_eq!(input.rows(0, 1), (vec![], 0, 0));
        assert_eq!(input.rows(1, 0), (vec![], 0, 0));
        assert_eq!(input.value(), "abc界");
    }
}
