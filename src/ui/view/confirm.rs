//! A request can start on a file or a menu row, or on the Apply footer
//! below a path field. Neither area confirms a save, discard, stop or removal.
use super::*;
use browser::{Destination, File};

impl View {
    pub(super) fn recheck_button(self) -> (i32, u16) {
        let width = self.cols.saturating_sub(2).min(24);
        (i32::from((self.cols - width) / 2), width)
    }

    fn choices(self, menu: &Menu) -> [(i32, u16, usize); 2] {
        let last = menu.items.len() - 1;
        let half = self.cols / 2;
        [
            (0, half, last - 1),
            (i32::from(half), self.cols - half, last),
        ]
    }

    pub(super) fn confirm_hit(self, menu: &Menu, (x, y): Point) -> Option<Action> {
        if y >= 2 {
            return None;
        }
        self.choices(menu).into_iter().find_map(|(left, width, i)| {
            (left..left + i32::from(width))
                .contains(&x)
                .then(|| menu.items[i].2.clone())
        })
    }

    pub(super) fn draw_confirmation(self, e: &Editor, g: &mut Grid, menu: &Menu) {
        for (left, width, i) in self.choices(menu) {
            let (key, name, action) = &menu.items[i];
            let color = if i + 1 == menu.items.len() {
                ACCENT
            } else {
                INK
            };
            let st = if i == menu.focus {
                bold(BG, color)
            } else {
                bold(color, CARD)
            };
            let label = if name.width() + 3 <= usize::from(width) {
                name.as_str()
            } else {
                match action {
                    Action::Credential(_) => "Remove",
                    Action::Discard if !e.dirty() => "Stop",
                    Action::File(File::DiscardThen(_)) | Action::Discard => "Discard",
                    _ => "Save",
                }
            };
            let width = width - u16::from(left == 0);
            g.fill(left, 0, width, 2, st);
            center(g, left, 0, width, &format!("{key} {label}"), st);
        }

        let y = (self.bar() / 2 - 1).max(2);
        let w = self.cols - 2;
        center(g, 1, y, w, &menu.title, bold(INK, BG));
        if let Action::File(File::DiscardThen(to)) = &menu.items.last().unwrap().2 {
            let next = match to {
                Destination::Open(p) | Destination::Recent(p) => format!("Open {}", file_name(p)),
                Destination::New(p) => format!("New {}", file_name(p)),
                Destination::Reload => "Reload from disk".into(),
            };
            center(
                g,
                1,
                y + 1,
                w,
                &preview(&file_name(e.doc.path()), w),
                style(WARNING, BG),
            );
            center(g, 1, y + 2, w, &preview(&next, w), style(MUTED, BG));
        } else if matches!(menu.items.last().unwrap().2, Action::Discard) {
            center(
                g,
                1,
                y + 1,
                w,
                &preview(&file_name(e.doc.path()), w),
                style(WARNING, BG),
            );
            center(g, 1, y + 2, w, "Then quit Weave", style(MUTED, BG));
        } else {
            center(g, 1, y + 1, w, "OpenAI API key", style(MUTED, BG));
        }
    }
}

fn file_name(path: &Path) -> String {
    browser::label(path.file_name().map(Path::new).unwrap_or(path))
}
