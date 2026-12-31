//! A client that stops reading must not pin the control loop while a child
//! is running. Bound pending bytes and the time an output frame can wait.
use std::{
    collections::VecDeque,
    io::{self, IsTerminal, Stdout},
    os::fd::{AsFd, OwnedFd},
    time::{Duration, Instant},
};

use rustix::fs::{self, FileType, OFlags};
use serde::Serialize;
use serde_json::Value;

pub const MAX_FRAME: usize = 2 * 1024 * 1024;
const MAX_PENDING: usize = 4 * 1024 * 1024;
const MAX_WAIT: Duration = Duration::from_secs(5);

/// Preserve valid Unicode. Escape control characters, literal backslashes
/// and non-UTF8 bytes. Only use this rendering for display.
pub fn label(text: &std::ffi::OsStr) -> String {
    let quoted = format!("{text:?}");
    quoted[1..quoted.len() - 1].to_owned()
}

// Preserve exact JSON, including v1 number lexemes. No line breaks, terminal
// escapes, direction overrides or invisible format characters from a task.
pub fn safe_json(value: &impl Serialize) -> anyhow::Result<String> {
    use std::fmt::Write;
    use unicode_width::UnicodeWidthChar;
    let text = serde_json::to_string(value)?;
    let mut result = String::with_capacity(text.len());
    for c in text.chars() {
        // JSON escapes below U+0020 already. Keep printable characters,
        // including CJK, while making zero-width marks, format controls,
        // unusual spaces and the review's space marker unambiguous.
        if c == '\u{7f}'
            || !c.is_ascii()
                && (c.width().unwrap_or(0) == 0
                    || c.is_whitespace()
                    || c.escape_debug().next() == Some('\\')
                    || c == '␠')
        {
            for unit in c.encode_utf16(&mut [0; 2]) {
                write!(result, "\\u{unit:04x}")?;
            }
        } else {
            result.push(c);
        }
    }
    Ok(result)
}

#[test]
fn exact_json_escapes_invisible_scalars_as_utf16() {
    let literal = "報告 λ\u{ad}\u{34f}\u{202e}\u{fe0f}\u{e0100}\u{a0}␠\\";
    let text = safe_json(&literal).unwrap();
    assert_eq!(
        text,
        r#""報告 λ\u00ad\u034f\u202e\ufe0f\udb40\udd00\u00a0\u2420\\""#
    );
    assert_eq!(serde_json::from_str::<String>(&text).unwrap(), literal);
}

pub struct Output {
    stdout: Stdout,
    terminal: Option<OwnedFd>,
    crlf: bool,
    original: Option<OFlags>,
    frames: VecDeque<(Instant, Vec<u8>)>,
    sent: usize,
    size: usize,
}

impl Output {
    pub fn new() -> io::Result<Self> {
        let stdout = io::stdout();
        let kind = FileType::from_raw_mode(fs::fstat(&stdout)?.st_mode);
        let original = if matches!(kind, FileType::Fifo | FileType::Socket) {
            let flags = fs::fcntl_getfl(&stdout)?;
            fs::fcntl_setfl(&stdout, flags | OFlags::NONBLOCK)?;
            Some(flags)
        } else {
            None
        };
        Ok(Self {
            stdout,
            terminal: None,
            crlf: false,
            original,
            frames: VecDeque::new(),
            sent: 0,
            size: 0,
        })
    }

    /// A dup would change O_NONBLOCK for the invoking shell too. Only use
    /// a separately opened terminal after verifying it is the same device.
    /// If the terminal cannot be reopened, retain the normal lifecycle
    /// output and skip advisory writes.
    pub fn foreground(human: bool) -> io::Result<Self> {
        use rustix::termios::{OutputModes, tcgetattr};
        let mut out = Self::new()?;
        if out.stdout.is_terminal() {
            out.terminal = reopen(&out.stdout).ok();
            out.crlf = human
                && tcgetattr(&out.stdout).is_ok_and(|s| {
                    !s.output_modes
                        .contains(OutputModes::OPOST | OutputModes::ONLCR)
                });
        }
        Ok(out)
    }

    pub fn narrow(&self) -> bool {
        rustix::termios::tcgetwinsize(&self.stdout).is_ok_and(|s| s.ws_col > 0 && s.ws_col < 28)
    }

    pub fn pending(&self) -> bool {
        !self.frames.is_empty()
    }

    pub fn send(&mut self, message: Value) -> io::Result<()> {
        self.line(serde_json::to_vec(&message)?)
    }

    pub fn line(&mut self, mut bytes: Vec<u8>) -> io::Result<()> {
        bytes.push(b'\n');
        if self.crlf {
            bytes = bytes
                .split(|&b| b == b'\n')
                .collect::<Vec<_>>()
                .join(b"\r\n".as_slice());
        }
        if bytes.len() > MAX_FRAME
            || self.size + bytes.len() > MAX_PENDING
            || self.frames.len() >= 64
        {
            return Err(io::Error::other("output queue full"));
        }
        self.size += bytes.len();
        self.frames.push_back((Instant::now(), bytes));
        self.flush()
    }

    /// Forward progress only if writing can start immediately. An in-flight
    /// line must finish for framing, even if a cancellation arrives meanwhile.
    pub fn progress(&mut self, message: Value) -> io::Result<()> {
        if !self.pending() {
            self.try_line(serde_json::to_vec(&message)?)?;
        }
        Ok(())
    }

    /// A notice can be omitted entirely under backpressure. Once any
    /// part of its line has been sent the remaining bytes must be queued.
    pub fn notice(&mut self, bytes: Vec<u8>) -> io::Result<bool> {
        if self.pending() || self.terminal.is_none() && self.original.is_none() {
            return Ok(false);
        }
        self.try_line(bytes)
    }

    fn try_line(&mut self, bytes: Vec<u8>) -> io::Result<bool> {
        debug_assert!(!self.pending());
        self.line(bytes)?;
        if self.sent == 0 && self.pending() {
            self.frames.clear();
            self.size = 0;
            return Ok(false);
        }
        Ok(true)
    }

    pub fn flush(&mut self) -> io::Result<()> {
        while let Some((queued, bytes)) = self.frames.front() {
            if queued.elapsed() > MAX_WAIT {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let fd = self
                .terminal
                .as_ref()
                .map_or(self.stdout.as_fd(), AsFd::as_fd);
            match rustix::io::write(fd, &bytes[self.sent..]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => self.sent += n,
                Err(rustix::io::Errno::INTR) => continue,
                Err(rustix::io::Errno::AGAIN) => return Ok(()),
                Err(e) => return Err(e.into()),
            }
            if self.sent == bytes.len() {
                self.size -= self.sent;
                self.sent = 0;
                self.frames.pop_front();
            }
        }
        Ok(())
    }

    pub fn disconnected(&self) -> bool {
        // An inherited PTY can lose its master without delivering SIGHUP.
        // Poll the original descriptor even if reopening it failed.
        // When there is no progress token, a closed reader may otherwise go
        // unnoticed until after a long command has already run.
        let mut fd = libc::pollfd {
            fd: libc::STDOUT_FILENO,
            // Darwin requires an interest in writes to return a pipe HUP.
            events: libc::POLLOUT,
            revents: 0,
        };
        // SAFETY: fd is the sole live entry and the timeout is zero.
        let status = unsafe { libc::poll(&mut fd, 1, 0) };
        // Darwin reports POLLNVAL for a live /dev/tty alias. Only treat
        // this flag as a lost reader for the pipe and socket transports.
        let invalid = self.original.is_some() && fd.revents & libc::POLLNVAL != 0;
        status > 0 && (invalid || fd.revents & (libc::POLLERR | libc::POLLHUP) != 0)
    }
}

fn reopen(stdout: &Stdout) -> io::Result<OwnedFd> {
    let name = rustix::termios::ttyname(stdout, Vec::new())?;
    let fd = fs::open(
        &name,
        OFlags::WRONLY | OFlags::NOCTTY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        fs::Mode::empty(),
    )?;
    let identity = |s: fs::Stat| (s.st_dev, s.st_ino, s.st_rdev);
    if !fd.is_terminal() || identity(fs::fstat(&fd)?) != identity(fs::fstat(stdout)?) {
        return Err(io::Error::other("terminal changed"));
    }
    Ok(fd)
}

impl Drop for Output {
    fn drop(&mut self) {
        if let Some(flags) = self.original {
            let _ = fs::fcntl_setfl(&self.stdout, flags);
        }
    }
}
