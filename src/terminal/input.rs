use super::{Duration, Event, Instant, Key, Mouse, QUERY_ID};
use std::collections::VecDeque;

const PASTE_END: &[u8] = b"\x1b[201~";
const MAX_PASTE: usize = 4 * 1024 * 1024;
const MAX_SEQUENCE: usize = 4096;
const ESC_DELAY: Duration = Duration::from_millis(50);

#[derive(Default)]
pub(super) struct Input {
    pub events: VecDeque<Event>,
    // None only during discovery. A late successful probe cannot revive graphics.
    pub graphics: Option<bool>,
    mode: Mode,
    buf: Vec<u8>,
}

#[derive(Clone, Copy, Default)]
enum Mode {
    #[default]
    Normal,
    Utf8,
    Escape(Instant),
    Csi,
    Apc,
    ApcEnd,
    Paste(usize),
}

impl Input {
    // A lone Escape is ambiguous. Only time out the prefix, never a partial
    // reply or paste, even when the caller reads with shorter timeouts.
    pub fn escape_delay(&self) -> Duration {
        match self.mode {
            Mode::Escape(since) => ESC_DELAY.saturating_sub(since.elapsed()),
            _ => Duration::MAX,
        }
    }

    pub fn idle(&mut self) {
        if self.escape_delay().is_zero() {
            self.key(Key::Esc);
            self.mode = Mode::Normal;
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        use Mode::*;
        for &b in bytes {
            self.mode = match self.mode {
                Normal => self.start(b),
                Utf8 if b & 0xc0 != 0x80 => self.start(b),
                Utf8 => {
                    self.buf.push(b);
                    match str::from_utf8(&self.buf) {
                        Ok(s) => {
                            self.key(Key::Char(s.chars().next().unwrap()));
                            Normal
                        }
                        Err(err) if err.error_len().is_none() => Utf8,
                        Err(_) => Normal,
                    }
                }
                Apc if b == 0x1b => ApcEnd,
                ApcEnd if b == b'\\' => {
                    if self.buf.len() <= MAX_SEQUENCE {
                        self.reply();
                    }
                    Normal
                }
                // An ESC interrupting a broken reply starts a new sequence.
                Escape(_) | ApcEnd => {
                    self.buf.clear();
                    match b {
                        b'[' | b'O' => Csi, // CSI or SS3 (application cursor keys)
                        b'_' => Apc,
                        _ => {
                            self.key(Key::Esc);
                            self.start(b)
                        }
                    }
                }
                Csi | Apc if b < 0x20 => self.start(b),
                Csi if (0x40..=0x7e).contains(&b) => {
                    if self.buf.len() <= MAX_SEQUENCE {
                        self.csi(b)
                    } else {
                        Normal
                    }
                }
                Csi | Apc => {
                    if self.buf.len() <= MAX_SEQUENCE {
                        self.buf.push(b);
                    }
                    self.mode
                }
                Paste(matched) => {
                    // Even an over-limit paste stays opaque until its terminator.
                    if self.buf.len() <= MAX_PASTE + PASTE_END.len() {
                        self.buf.push(b);
                    }
                    let matched = if b == PASTE_END[matched] {
                        matched + 1
                    } else {
                        usize::from(b == PASTE_END[0])
                    };
                    if matched == PASTE_END.len() {
                        self.buf.truncate(self.buf.len() - matched);
                        if self.buf.len() <= MAX_PASTE {
                            self.events.push_back(Event::Paste(
                                String::from_utf8_lossy(&self.buf).into_owned(),
                            ));
                        } else {
                            self.events.push_back(Event::PasteTooLarge);
                        }
                        self.buf = Vec::new();
                        Normal
                    } else {
                        Paste(matched)
                    }
                }
            };
        }
    }

    fn start(&mut self, b: u8) -> Mode {
        match b {
            0x1b => return Mode::Escape(Instant::now()),
            b'\r' | b'\n' => self.key(Key::Enter),
            b'\t' => self.key(Key::Tab),
            8 | 127 => self.key(Key::Backspace),
            1..=26 => self.key(Key::Ctrl((b'a' + b - 1) as char)),
            32..=126 => self.key(Key::Char(b as char)),
            0xc2..=0xf4 => {
                self.buf.clear();
                self.buf.push(b);
                return Mode::Utf8;
            }
            _ => {}
        }
        Mode::Normal
    }

    fn key(&mut self, key: Key) {
        self.events.push_back(Event::Key(key));
    }

    fn reply(&mut self) {
        let Some((fields, result)) = str::from_utf8(&self.buf)
            .ok()
            .and_then(|s| s.strip_prefix('G'))
            .and_then(|s| s.split_once(';'))
        else {
            return;
        };
        let id = fields
            .split(',')
            .find_map(|s| s.strip_prefix("i=")?.parse().ok());
        if id == Some(QUERY_ID) {
            self.graphics.get_or_insert(result == "OK");
        } else if id == Some(crate::pixels::image_id()) && result != "OK" {
            self.graphics = Some(false);
        }
    }

    fn csi(&mut self, last: u8) -> Mode {
        let Ok(args) = str::from_utf8(&self.buf) else {
            return Mode::Normal;
        };
        if last == b'c' && args.starts_with('?') {
            self.graphics.get_or_insert(false);
        } else if matches!(last, b'M' | b'm') {
            if let Some(event) = mouse(args, last) {
                self.events.push_back(event);
            }
        } else if last == b'~' && args == "200" {
            self.buf.clear();
            return Mode::Paste(0);
        } else if args.bytes().all(|b| b.is_ascii_digit() || b == b';') {
            let first = args.split(';').next().unwrap();
            self.key(match (last, first) {
                (b'A', _) => Key::Up,
                (b'B', _) => Key::Down,
                (b'C', _) => Key::Right,
                (b'D', _) => Key::Left,
                (b'Z', _) => Key::BackTab,
                (b'H', _) | (b'~', "1" | "7") => Key::Home,
                (b'F', _) | (b'~', "4" | "8") => Key::End,
                (b'~', "3") => Key::Delete,
                (b'~', "5") => Key::PageUp,
                (b'~', "6") => Key::PageDown,
                _ => return Mode::Normal,
            });
        }
        Mode::Normal
    }
}

fn mouse(args: &str, last: u8) -> Option<Event> {
    let mut fields = args.strip_prefix('<')?.split(';');
    let button = fields.next()?.parse::<u8>().ok()?;
    let control = button & 16 != 0;
    let shifted = button & 4 != 0;
    let button = button & !(4 | 8 | 16);
    let x = fields.next()?.parse::<u16>().ok()?.checked_sub(1)?;
    let y = fields.next()?.parse::<u16>().ok()?.checked_sub(1)?;
    if fields.next().is_some() {
        return None;
    }
    let action = match (button, last) {
        (0, b'M') => Mouse::Down,
        (32, b'M') => Mouse::Drag,
        (0 | 3, b'm') => Mouse::Up,
        (64, b'M') if control => Mouse::ZoomIn,
        (65, b'M') if control => Mouse::ZoomOut,
        (64 | 65, b'M') if shifted => {
            if button == 64 {
                Mouse::ScrollLeft
            } else {
                Mouse::ScrollRight
            }
        }
        (66, b'M') => Mouse::ScrollLeft,
        (67, b'M') => Mouse::ScrollRight,
        (64, b'M') => Mouse::ScrollUp,
        (65, b'M') => Mouse::ScrollDown,
        _ => return None,
    };
    Some(Event::Mouse(action, x, y))
}

#[cfg(test)]
mod tests;
