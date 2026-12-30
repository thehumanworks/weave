//! At overview scales the whole card is a handle. At larger scales the
//! projected ports leave space for a second header row and a longer preview.
use super::*;

impl Editor {
    pub(super) fn draw_overview(
        &self,
        g: &mut Grid,
        y: i32,
        node: &Node,
        index: usize,
        c: &Card,
        label: &str,
    ) {
        let bg = if c.selected { ACTIVE } else { CARD };
        let number = if c.selected {
            bold(BG, MINT)
        } else {
            bold(MUTED, bg)
        };
        g.text(c.x, y, c.w, &format!("#{}", index + 1), number);
        if let Some((id, region)) = self.counted_loop(&node.id) {
            // Even the smallest card fits "#256+255".
            let tag = loop_tag(node, id, region, usize::from(c.w - 4));
            let width = tag.len() as u16;
            g.text(c.x + i32::from(c.w - width), y, width, &tag, bold(SKY, bg));
        }

        let state = bold(state_color(label), bg);
        let pad = u16::from(c.h == 2);
        g.text(
            c.x + i32::from(pad),
            y + 1,
            c.w - pad,
            &preview(&node.id, c.w - pad),
            bold(if c.selected { INK } else { c.accent }, bg),
        );
        if c.h > 2 {
            g.text(c.x, y + 2, c.w, &preview(label, c.w), state);
            return;
        }
        let mark = match label {
            "ready" => "·",
            "running" | "undoing" => "▶",
            "succeeded" => "✓",
            "skipped" => "↷",
            "pending" | "undo wait" => "…",
            "placing" => "✚",
            "undo done" => "↶",
            _ => "!",
        };
        g.text(c.x, y + 1, 1, mark, state);
    }
}

pub(super) fn draw_preview(
    g: &mut Grid,
    x: i32,
    rows: std::ops::Range<i32>,
    width: u16,
    mut text: &str,
    st: Style,
) {
    let bottom = rows.end - 1;
    for y in rows {
        if y == bottom {
            g.text(x, y, width, &preview(text, width), st);
            break;
        }
        // Looking for a newline with lines() could scan a whole 8 MiB input.
        let (line, tail) = split_label(text, width);
        let (row, rest) = if let Some(next) = tail
            .strip_prefix("\r\n")
            .or_else(|| tail.strip_prefix(['\n', '\r']))
        {
            (line, next)
        } else if tail.is_empty() {
            (line, tail)
        } else {
            paragraph_row(text, width)
        };
        g.text(x, y, width, row, st);
        if rest.is_empty() {
            break;
        }
        text = rest;
    }
}

#[test]
fn expanded_preview_wraps_words_and_newlines_inside_the_footer() {
    let st = style(INK, CARD);
    let mut grid = Grid::new(10, 5, st);
    draw_preview(&mut grid, 1, 1..4, 8, "echo 界面\r\nnext line", st);
    let mut expected = Grid::new(10, 5, st);
    expected.text(1, 1, 8, "echo", st);
    expected.text(1, 2, 8, "界面", st);
    expected.text(1, 3, 8, "next li…", st);
    let mut diff = Vec::new();
    grid.write(Some(&expected), &mut diff);
    assert!(diff.is_empty());
}

#[test]
fn both_renderers_keep_identity_and_reveal_ports_and_more_text_on_zoom() {
    let graph = weave::document::parse(br#"{
        "version":1,
        "nodes":[{"id":"draft","task":{"kind":"shell","command":"printf one\nprintf two","inputs":{"unusually_long_input":"text"}}}],
        "edges":[],
        "loops":[{"start":"draft","end":"draft","repeats":255,"feedback":"draft.unusually_long_input"}]
    }"#).unwrap();
    let mut e = Editor::load(Document::create(Path::new("unused.json"), graph), 1).unwrap();
    let size = Size {
        cols: 60,
        rows: 18,
        pixel_width: 480,
        pixel_height: 288,
    };
    let v = View::new(size);
    for renderer in [Renderer::TextOnly, Renderer::Kitty] {
        e.renderer = renderer;
        for zoom in [Zoom::Map, Zoom::Compact, Zoom::Large, Zoom::Detail] {
            e.zoom = zoom;
            e.focus(v);
            let mut pixels = Vec::new();
            let grid = e.draw(v, size, &mut Pixels::default(), &mut pixels);
            let mut out = Vec::new();
            grid.write(None, &mut out);
            let text = String::from_utf8(out).unwrap();
            assert_eq!(!pixels.is_empty(), renderer == Renderer::Kitty);
            for label in ["#1", "draft", "+255"] {
                assert!(text.contains(label), "{zoom:?} missing {label}");
            }
            for label in ["unusually_long_input", "printf one", "printf two"] {
                assert_eq!(text.contains(label), !zoom.overview(), "{zoom:?} {label}");
            }
        }
    }
}
