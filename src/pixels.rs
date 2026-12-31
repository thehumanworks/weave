//! One opaque Kitty placement below the terminal's text. Geometry and hit
//! testing stay in cells. Only this module needs the pixel dimensions.
use std::{io::Write, ops::Range};

use base64::{Engine, engine::general_purpose::STANDARD};
use sirocco::{
    Format,
    deflate::{Encoder, Flush, Level},
};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Point, Stroke, Transform,
};

use crate::{layout::CARD_WIDTH, terminal::Size};

/// Shared by the terminal grid and the opaque Kitty image underneath it.
pub mod palette {
    pub const BG: u32 = 0x0a0a0a;
    pub const CARD: u32 = 0x151515;
    pub const ACTIVE: u32 = 0x281416;
    pub const BORDER: u32 = 0x716d68;
    pub const ACCENT: u32 = 0xff4149;
}

use palette::*;

type Canvas = (u16, u16, u16, u16);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scene {
    pub cards: Vec<Card>,
    pub wires: Vec<Wire>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Card {
    pub x: i32,
    pub y: i32,
    pub w: u16,
    pub h: u16,
    pub accent: u32,
    pub selected: bool,
    pub ports: Vec<(i32, i32)>,
    /// Terminal labels interrupting the top stroke, in card-relative cells.
    pub badge: Range<u16>,
    pub tag: Range<u16>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wire {
    pub points: Vec<(i32, i32)>,
    pub color: u32,
}

impl Scene {
    // Include every bend, including off-screen endpoints of a crossing.
    // A cell contains the complete outer stroke and its shadow.
    fn bounds(&self, cols: u16, rows: u16) -> Option<Canvas> {
        let cards = self.cards.iter().flat_map(|c| {
            [
                (c.x, c.y),
                (
                    c.x.saturating_add(i32::from(c.w) - 1),
                    c.y.saturating_add(i32::from(c.h) - 1),
                ),
            ]
        });
        let wires = self.wires.iter().flat_map(|w| w.points.iter().copied());
        let (mut left, mut top, mut right, mut bottom) = (i32::from(cols), i32::from(rows), 0, 0);
        for (x, y) in cards.chain(wires) {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x.saturating_add(1));
            bottom = bottom.max(y.saturating_add(1));
        }
        let (x, y) = (left.max(0), top.max(0));
        let (width, height) = (right.min(cols.into()) - x, bottom.min(rows.into()) - y);
        (width > 0 && height > 0).then_some((x as u16, y as u16, width as u16, height as u16))
    }
}

pub fn image_id() -> u32 {
    0x5700_0000 | (std::process::id() & 0x00ff_ffff)
}

#[derive(Default)]
pub struct Pixels {
    last: Option<(Scene, Size, Canvas)>,
}

impl Pixels {
    /// False means the caller should draw the same scene in text.
    pub fn paint(&mut self, out: &mut Vec<u8>, scene: &Scene, size: Size, canvas: Canvas) -> bool {
        if let Some((previous, screen, rect)) = &self.last
            && size == *screen
            && canvas == *rect
            && scene == previous
        {
            return true;
        }
        let (x, y, w, h) = canvas;
        if w == 0
            || h == 0
            || x as u32 + w as u32 > size.cols.into()
            || y as u32 + h as u32 > size.rows.into()
            || size.pixel_width < size.cols
            || size.pixel_height < size.rows
        {
            self.clear(out);
            return false;
        }
        let Some((dx, dy, cols, rows)) = scene.bounds(w, h) else {
            self.clear(out);
            return true;
        };
        let (x, y) = (x + dx, y + dy);
        let Some(bitmap) = render(scene, size, (dx, dy, cols, rows)) else {
            self.clear(out);
            return false;
        };

        // The opaque background makes tiny-skia's premultiplied RGBA valid
        // straight RGBA too. Avoid a full-image conversion and a second copy.
        let mut deflate = Encoder::new(Format::Zlib, Level::new(5));
        write!(
            out,
            "\x1b[{};{}H\x1b_Ga=T,t=d,f=32,o=z,i={},p=1,q=1,C=1,z=-1,s={},v={},c={cols},r={rows},",
            y + 1,
            x + 1,
            image_id(),
            bitmap.width(),
            bitmap.height()
        )
        .unwrap();
        // Each full chunk is 4096 base64 bytes with no padding. Only the
        // first APC carries the image and placement metadata.
        let mut compressed = [0; 3072];
        let mut encoded = [0; 4096];
        loop {
            // Retain the original input for the encoder's window. It
            // tracks consumed bytes across calls until the trailer fits.
            let chunk = deflate.compress(bitmap.data(), &mut compressed, Flush::Finish);
            out.extend_from_slice(if chunk.done { b"m=0;" } else { b"m=1;" });
            let n = STANDARD.encode_slice(chunk.output, &mut encoded).unwrap();
            out.extend_from_slice(&encoded[..n]);
            out.extend_from_slice(b"\x1b\\");
            if chunk.done {
                break;
            }
            out.extend_from_slice(b"\x1b_G");
        }
        self.last = Some((scene.clone(), size, canvas));
        true
    }

    pub fn clear(&mut self, out: &mut Vec<u8>) {
        if self.last.take().is_some() {
            write!(out, "\x1b_Ga=d,d=I,i={},q=2\x1b\\", image_id()).unwrap();
        }
    }
}

struct Surface {
    bitmap: Pixmap,
    cell: Point,
    unit: f32,
    origin: (u16, u16),
}

fn render(scene: &Scene, size: Size, (x, y, cols, rows): Canvas) -> Option<Pixmap> {
    if cols == 0
        || rows == 0
        || x.checked_add(cols)? > size.cols
        || y.checked_add(rows)? > size.rows
    {
        return None;
    }
    let width = (size.pixel_width as f32 * cols as f32 / size.cols as f32).round() as u32;
    let height = (size.pixel_height as f32 * rows as f32 / size.rows as f32).round() as u32;
    // TTY dimensions can be arbitrary. Allow a native 5K canvas, cap the
    // backing store at 64 MiB and reject grids with subpixel cells.
    if width < cols as u32
        || height < rows as u32
        || width.max(height) > 8192
        || width * height > 16 * 1024 * 1024
    {
        return None;
    }
    let cell = Point::from_xy(width as f32 / cols as f32, height as f32 / rows as f32);
    let mut surface = Surface {
        bitmap: Pixmap::new(width, height)?,
        cell,
        unit: cell.x.min(cell.y).min(64.),
        origin: (x, y),
    };
    surface.bitmap.fill(color(BG));
    for wire in &scene.wires {
        surface.wire(wire);
    }
    for card in &scene.cards {
        surface.card(card);
    }
    Some(surface.bitmap)
}

fn color(rgb: u32) -> Color {
    Color::from_rgba8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255)
}

fn paint(rgb: u32) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(color(rgb));
    paint
}

impl Surface {
    fn center(&self, (x, y): (i32, i32)) -> Point {
        // Clamp beyond the widest bend. Orthogonal segments crossing the
        // viewport survive even when *both* ends are very far off screen.
        let pad = 4. * self.unit;
        Point::from_xy(
            ((x as f32 + 0.5 - self.origin.0 as f32) * self.cell.x)
                .clamp(-pad, self.bitmap.width() as f32 + pad),
            ((y as f32 + 0.5 - self.origin.1 as f32) * self.cell.y)
                .clamp(-pad, self.bitmap.height() as f32 + pad),
        )
    }

    fn fill(&mut self, path: &Path, rgb: u32) {
        self.bitmap.fill_path(
            path,
            &paint(rgb),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    fn stroke(&mut self, path: &Path, rgb: u32, width: f32) {
        let stroke = Stroke {
            width: (self.unit * width).max(1.),
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        self.bitmap
            .stroke_path(path, &paint(rgb), &stroke, Transform::identity(), None);
    }

    fn wire(&mut self, wire: &Wire) {
        let mut points: Vec<_> = wire.points.iter().map(|&p| self.center(p)).collect();
        points.dedup();
        if points.len() < 2 {
            return;
        }
        let mut path = PathBuilder::new();
        path.move_to(points[0].x, points[0].y);
        for bend in points.windows(3) {
            let p = bend[1];
            let mut from = bend[0] - p;
            let mut to = bend[2] - p;
            let radius = (self.unit * 1.25).min(0.5 * from.length().min(to.length()));
            from.set_length(radius);
            to.set_length(radius);
            path.line_to(p.x + from.x, p.y + from.y);
            path.quad_to(p.x, p.y, p.x + to.x, p.y + to.y);
        }
        let end = points[points.len() - 1];
        path.line_to(end.x, end.y);
        // A little chevron on the approach to the input port.
        let mut direction = end - points[points.len() - 2];
        if direction.length() >= 1.8 * self.unit {
            direction.set_length(self.unit * 0.4);
            let normal = Point::from_xy(-direction.y, direction.x);
            let tip = end - direction - direction;
            let base = tip - direction;
            path.move_to(base.x + normal.x, base.y + normal.y);
            path.line_to(tip.x, tip.y);
            path.line_to(base.x - normal.x, base.y - normal.y);
        }
        if let Some(path) = path.finish() {
            self.stroke(&path, BG, 0.54);
            self.stroke(&path, wire.color, 0.21);
        }
    }

    // Kitty at z=-1 paints over cell backgrounds. Paint the same backing
    // under the glyphs, even for a label that straddles the viewport edge.
    fn cells(&mut self, card: &Card, span: Range<u16>, rows: u16, rgb: u32) {
        if span.is_empty() {
            return;
        }
        let x = card.x.saturating_add(i32::from(span.start));
        if let Some(rect) = tiny_skia::Rect::from_xywh(
            (x as f32 - self.origin.0 as f32) * self.cell.x,
            (card.y as f32 - self.origin.1 as f32) * self.cell.y,
            span.len() as f32 * self.cell.x,
            f32::from(rows) * self.cell.y,
        ) {
            self.bitmap
                .fill_rect(rect, &paint(rgb), Transform::identity(), None);
        }
    }

    fn card(&mut self, card: &Card) {
        let face = if card.selected { ACTIVE } else { CARD };
        let badge = if card.selected { ACCENT } else { face };
        if card.w < CARD_WIDTH {
            // Overview cards have no gutter. A centred stroke would run
            // through the name and state on their outermost cells.
            self.cells(card, 0..card.w, card.h, face);
            self.cells(card, card.badge.clone(), 1, badge);
            return;
        }
        let a = self.center((card.x, card.y));
        let b = self.center((
            card.x.saturating_add(card.w as i32 - 1),
            card.y.saturating_add(card.h as i32 - 1),
        ));
        if b.x <= a.x || b.y <= a.y {
            return;
        }
        let r = (self.unit * 1.1).min((b.x - a.x).min(b.y - a.y) * 0.5);
        let mut path = PathBuilder::new();
        path.move_to(a.x + r, a.y);
        path.line_to(b.x - r, a.y);
        path.quad_to(b.x, a.y, b.x, a.y + r);
        path.line_to(b.x, b.y - r);
        path.quad_to(b.x, b.y, b.x - r, b.y);
        path.line_to(a.x + r, b.y);
        path.quad_to(a.x, b.y, a.x, b.y - r);
        path.line_to(a.x, a.y + r);
        path.quad_to(a.x, a.y, a.x + r, a.y);
        path.close();
        let path = path.finish().unwrap();
        self.bitmap.fill_path(
            &path,
            &paint(0x000000),
            FillRule::Winding,
            Transform::from_translate(0., self.unit * 0.34),
            None,
        );
        self.fill(&path, face);
        if card.selected {
            self.stroke(&path, ACCENT, 0.2);
        } else {
            self.stroke(&path, BORDER, 0.12);
        }
        self.cells(card, card.badge.clone(), 1, badge);
        self.cells(card, card.tag.clone(), 1, face);
        for &port in &card.ports {
            let p = self.center(port);
            if let Some(ring) = PathBuilder::from_circle(p.x, p.y, self.unit * 0.36) {
                self.fill(&ring, BG);
                self.stroke(&ring, card.accent, 0.2);
            }
        }
    }
}

#[cfg(test)]
mod tests;
