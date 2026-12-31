//! Unix terminal session. One decoder owns input during discovery and editing.
use std::{
    io::{self, IsTerminal, Write},
    time::{Duration, Instant},
};

mod input;
use input::Input;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    pub pixel_width: u16,
    pub pixel_height: u16,
}

impl Size {
    /// Query stdout without entering raw mode or switching screens.
    pub fn stdout() -> io::Result<Size> {
        // SAFETY: TIOCGWINSZ writes a winsize into the supplied pointer.
        let size = unsafe {
            let mut size: libc::winsize = std::mem::zeroed();
            check(libc::ioctl(
                libc::STDOUT_FILENO,
                libc::TIOCGWINSZ,
                &mut size,
            ))?;
            size
        };
        Ok(Size {
            cols: size.ws_col,
            rows: size.ws_row,
            pixel_width: size.ws_xpixel,
            pixel_height: size.ws_ypixel,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Key(Key),
    Mouse(Mouse, u16, u16),
    Paste(String),
    /// No content is delivered, but a pending press must still be cancelled.
    PasteTooLarge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Ctrl(char),
    Left,
    Right,
    Up,
    Down,
    Backspace,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    Tab,
    BackTab,
    Enter,
    Esc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mouse {
    Down,
    Drag,
    Up,
    ScrollUp,
    ScrollDown,
    ScrollLeft,
    ScrollRight,
    ZoomIn,
    ZoomOut,
}

const ENTER: &[u8] = b"\x1b[?1049h\x1b[?25l\x1b[?1002h\x1b[?1006h\x1b[?2004h";
const LEAVE: &[u8] = b"\x1b[?2004l\x1b[?1006l\x1b[?1002l\x1b[0m\x1b[?25h\x1b[?1049l";
const QUERY_ID: u32 = 73191;

pub struct Terminal {
    original: libc::termios,
    input: Input,
}

impl Terminal {
    pub fn open(probe: bool) -> io::Result<Self> {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return Err(io::Error::other("interactive mode requires a terminal"));
        }
        // SAFETY: tcgetattr initializes the POD termios before we use it.
        let original = unsafe {
            let mut settings = std::mem::zeroed();
            check(libc::tcgetattr(libc::STDIN_FILENO, &mut settings))?;
            settings
        };
        let mut raw = original;
        // SAFETY: raw is initialized, writable and local.
        unsafe { libc::cfmakeraw(&mut raw) };
        raw.c_cc[libc::VMIN] = 1;
        raw.c_cc[libc::VTIME] = 0;
        let mut term = Self {
            original,
            input: Input::default(),
        };
        // TCSANOW preserves keystrokes already waiting at startup.
        configure(&raw)?;
        send(ENTER)?;
        if probe {
            // A primary device attributes reply bounds the wait on text terminals.
            send(format!("\x1b_Ga=q,t=d,f=24,s=1,v=1,i={QUERY_ID};AAAA\x1b\\\x1b[c").as_bytes())?;
            term.wait(Duration::from_millis(250), true)?;
        }
        term.input.graphics.get_or_insert(false);
        Ok(term)
    }

    pub fn size(&self) -> io::Result<Size> {
        Size::stdout()
    }

    pub fn kitty(&self) -> bool {
        self.input.graphics == Some(true)
    }

    pub fn read(&mut self, timeout: Duration) -> io::Result<Option<Event>> {
        self.wait(timeout, false)?;
        Ok(self.input.events.pop_front())
    }

    /// Never wait or cross a key, press, or release to batch motion.
    pub fn queued_drag(&mut self) -> Option<Event> {
        match self.input.events.front()? {
            Event::Mouse(Mouse::Drag, ..) => self.input.events.pop_front(),
            _ => None,
        }
    }

    fn wait(&mut self, timeout: Duration, probing: bool) -> io::Result<()> {
        let start = Instant::now();
        let mut fd = libc::pollfd {
            fd: libc::STDIN_FILENO,
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            let remaining = timeout.saturating_sub(start.elapsed());
            let delay = self.input.escape_delay().min(remaining);
            if (probing && self.input.graphics.is_some())
                || (!probing && !self.input.events.is_empty())
            {
                return Ok(());
            }
            let millis = delay.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128);
            // SAFETY: the array has one element and stdin has a single reader.
            let ready = unsafe { libc::poll(&mut fd, 1, millis as i32) };
            let ready = match check(ready) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => return Ok(()),
                result => result?,
            };
            if ready == 0 {
                // Rendering can take longer than ESC_DELAY. Check for a queued
                // continuation before interpreting a prefix as an Escape key.
                self.input.idle();
            } else {
                let mut bytes = [0u8; 4096];
                // SAFETY: read is limited to the length of the writable buffer.
                let n = unsafe { libc::read(fd.fd, bytes.as_mut_ptr().cast(), bytes.len()) };
                if n < 0 {
                    let err = io::Error::last_os_error();
                    return match err.kind() {
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock => Ok(()),
                        _ => Err(err),
                    };
                }
                if n == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                self.input.feed(&bytes[..n as usize]);
            }
            if start.elapsed() >= timeout {
                return Ok(());
            }
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = send(LEAVE);
        let _ = configure(&self.original);
    }
}

/// Prefer the desktop clipboard locally. Over SSH, target the terminal on
/// the user's machine, not the host running Weave. OSC 52 has no write ACK.
pub fn copy(text: &str) -> io::Result<&'static str> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::{
        env,
        process::{Command, Stdio},
    };

    if env::var_os("SSH_TTY").is_none() && env::var_os("SSH_CONNECTION").is_none() {
        let helper = if cfg!(target_os = "macos") {
            Some(("/usr/bin/pbcopy", &[][..]))
        } else if env::var_os("WAYLAND_DISPLAY").is_some() {
            Some(("wl-copy", &[][..]))
        } else if env::var_os("DISPLAY").is_some() {
            Some(("xclip", &["-selection", "clipboard"][..]))
        } else {
            None
        };
        if let Some((program, args)) = helper
            && let Ok(mut child) = Command::new(program)
                .args(args)
                .env_remove("OPENAI_API_KEY")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        {
            let written = child.stdin.take().unwrap().write_all(text.as_bytes());
            if child.wait()?.success() && written.is_ok() {
                return Ok("Copied to clipboard");
            }
        }
    }
    let mut sequence = String::from("\x1b]52;c;");
    STANDARD.encode_string(text, &mut sequence);
    sequence.push('\x07');
    send(sequence.as_bytes())?;
    Ok("Sent to terminal clipboard · OSC 52")
}

fn send(bytes: &[u8]) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(bytes)?;
    out.flush()
}

fn configure(settings: &libc::termios) -> io::Result<()> {
    loop {
        // SAFETY: settings contains a valid termios for this stdin.
        let result = unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, settings) };
        match check(result) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => return result.map(drop),
        }
    }
}

fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}
