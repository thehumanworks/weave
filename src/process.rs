//! One worker services all three pipes. No reader or writer thread can outlive a run.
use std::collections::VecDeque;
use std::io::{self, BufRead, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};

pub const STDOUT_LIMIT: usize = 1024 * 1024;
const STDERR_LIMIT: usize = 16 * 1024;
const STDOUT_DIAGNOSTIC_LIMIT: usize = 1024;
const TICK: Duration = Duration::from_millis(20);
const DRAIN_GRACE: Duration = Duration::from_millis(250);

#[derive(Copy, Debug, Clone, Eq, PartialEq)]
pub enum Stream {
    Stdout,
    Stderr,
}

#[derive(Debug)]
pub struct Outcome<T = String> {
    pub stdout: Result<T, String>,
    pub stderr: String,
}

/// The callback runs on the worker and must return promptly. Chunks may split
/// UTF-8 characters. Only a successful result publishes the complete value.
/// A command must wait for any descendants that inherit its output pipes.
pub fn run(
    command: &mut Command,
    mut input: &[u8],
    timeout: impl Into<Option<Duration>>,
    cancel: &AtomicBool,
    on_chunk: impl FnMut(Stream, &[u8]),
) -> Outcome {
    stream(command, &mut input, None, timeout, cancel, on_chunk)
}

/// Like [`run`], with streamed stdin. If supplied, the binary sink receives all
/// stdout in place of previews, diagnostics and text capture. Success returns
/// empty text. Discard the sink on failure as it may contain partial output.
/// Both endpoints run on the polling worker and must make progress promptly.
pub fn stream(
    command: &mut Command,
    input: &mut dyn BufRead,
    binary_stdout: Option<&mut dyn Write>,
    timeout: impl Into<Option<Duration>>,
    cancel: &AtomicBool,
    on_chunk: impl FnMut(Stream, &[u8]),
) -> Outcome {
    let mut tail = VecDeque::new();
    let stdout = execute(
        command,
        input,
        binary_stdout,
        timeout.into(),
        cancel,
        on_chunk,
        &mut tail,
    );
    Outcome {
        stdout: stdout.map_err(|error| format!("{error:#}")),
        stderr: diagnostic_tail(tail.make_contiguous(), STDERR_LIMIT),
    }
}

fn diagnostic_tail(bytes: &[u8], limit: usize) -> String {
    let suffix = &bytes[bytes.len().saturating_sub(limit)..];
    // Invalid bytes may expand into three-byte replacement characters.
    let mut text = String::from_utf8_lossy(suffix).into_owned();
    let mut start = text.len().saturating_sub(limit);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text.drain(..start);
    text
}

struct Group {
    child: Child,
    reaped: bool,
}

impl Group {
    fn reap(&mut self, abort: bool) -> io::Result<ExitStatus> {
        // No background jobs from this step should survive it, even if they
        // closed their pipes. A command must wait for work it wants to keep.
        // SAFETY: The unreaped leader pins this PGID, including on callback panic.
        unsafe { libc::killpg(self.child.id() as _, libc::SIGKILL) };
        if abort {
            // The command itself may have joined a different process group.
            let _ = self.child.kill();
        }
        let status = self.child.wait()?;
        self.reaped = true;
        Ok(status)
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if !self.reaped {
            let _ = self.reap(true);
        }
    }
}

fn execute(
    command: &mut Command,
    input: &mut dyn BufRead,
    mut binary_stdout: Option<&mut dyn Write>,
    timeout: Option<Duration>,
    cancel: &AtomicBool,
    mut on_chunk: impl FnMut(Stream, &[u8]),
    tail: &mut VecDeque<u8>,
) -> Result<String> {
    // On Darwin a pipe and its close-on-exec flag are set by separate
    // syscalls. A concurrent spawn can inherit a sibling's writer and
    // prevent EOF. Only creation is serialized. Children run in parallel.
    static SPAWN: Mutex<()> = Mutex::new(());
    let start;
    let child = {
        let _guard = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(!cancel.load(Ordering::Relaxed), "cancelled");
        if let Some(limit) = timeout {
            ensure!(!limit.is_zero(), "timed out after {limit:?}");
        }
        start = Instant::now();
        command
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("starting command")?
    };
    let mut group = Group {
        child,
        reaped: false,
    };
    let child = &mut group.child;
    let pid = child.id();
    let out = child.stdout.as_mut().unwrap();
    let err = child.stderr.as_mut().unwrap();
    let mut pipes = [
        pipe(child.stdin.as_ref().unwrap(), libc::POLLOUT)?,
        pipe(out, libc::POLLIN)?,
        pipe(err, libc::POLLIN)?,
    ];
    let mut streams: [(&mut dyn Read, Stream); 2] = [(out, Stream::Stdout), (err, Stream::Stderr)];
    let mut stdout = Vec::new();
    let mut buf = [0; STDERR_LIMIT];
    let mut input_complete = false;
    let mut exited = None;
    let mut exit_delay = Duration::from_micros(250);
    loop {
        if exited.is_none() {
            exited = observe_exit(pid)?;
        }
        // Probe for EOF even if the child exited just after our last write.
        // Closing stdin on EPIPE leaves any unwritten bytes unconsumed.
        let pending = child.stdin.as_ref().map(|_| input.fill_buf());
        // Publication requires observing the exit and EOF before the deadline.
        ensure!(!cancel.load(Ordering::Relaxed), "cancelled");
        let left = if let Some(limit) = timeout {
            let remaining = limit.saturating_sub(start.elapsed());
            ensure!(!remaining.is_zero(), "timed out after {limit:?}");
            remaining
        } else {
            TICK // Keep polling for cancellation, even without a deadline.
        };
        let pending = match pending {
            Some(Ok(bytes)) => {
                input_complete = bytes.is_empty();
                &bytes[..bytes.len().min(buf.len())]
            }
            Some(Err(e)) if e.kind() == io::ErrorKind::Interrupted => continue,
            Some(Err(e)) => return Err(e).context("reading stdin source"),
            None => &[],
        };
        let drained = pipes[1].fd < 0 && pipes[2].fd < 0;
        if let Some((when, ok)) = exited
            && (drained || when.elapsed() >= DRAIN_GRACE)
        {
            if !ok {
                let status = group.reap(true)?;
                if tail.is_empty() {
                    let detail = diagnostic_tail(&stdout, STDOUT_DIAGNOSTIC_LIMIT);
                    let detail = detail.trim();
                    if !detail.is_empty() {
                        bail!("{status}, stdout: {detail}");
                    }
                }
                bail!("{status}");
            }
            ensure!(drained, "descendant kept an output pipe open after exit");
            ensure!(input_complete, "stdin closed before all input was written");
            let value = String::from_utf8(stdout).context("invalid UTF-8 on stdout")?;
            group.reap(false)?;
            return Ok(value);
        }
        if input_complete || exited.is_some() {
            child.stdin.take();
            pipes[0].fd = -1;
        }
        if drained && pipes[0].fd < 0 {
            // EOF often precedes exit by microseconds. No descriptor remains to
            // wake poll, so recheck promptly, backing off if the child runs on.
            std::thread::sleep(left.min(exit_delay));
            exit_delay = (exit_delay * 2).min(TICK);
            continue;
        }
        // One operation per ready pipe per turn keeps deadlines and both streams fair.
        let ms = left.min(TICK).as_millis().max(1) as i32;
        // SAFETY: poll borrows exactly this array for the duration of the call.
        if unsafe { libc::poll(pipes.as_mut_ptr(), pipes.len() as _, ms) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error.into());
        }
        if pipes[0].revents != 0
            && let Some(writer) = &mut child.stdin
        {
            match writer.write(pending) {
                Ok(0) => bail!("no progress writing stdin"),
                Ok(n) => input.consume(n),
                Err(e) if retry(&e) => (),
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => {
                    child.stdin.take();
                    pipes[0].fd = -1;
                }
                Err(e) => return Err(e).context("writing stdin"),
            }
        }
        for (fd, (reader, stream)) in pipes[1..].iter_mut().zip(&mut streams) {
            if fd.revents == 0 {
                continue;
            }
            let sink = binary_stdout.as_mut().filter(|_| *stream == Stream::Stdout);
            let n = match reader.read(&mut buf) {
                Ok(0) => {
                    if let Some(sink) = sink {
                        sink.flush().context("flushing binary stdout")?;
                    }
                    fd.fd = -1;
                    continue;
                }
                Ok(n) => n,
                Err(e) if retry(&e) => continue,
                Err(e) => return Err(e).context("reading command output"),
            };
            let bytes = &buf[..n];
            if let Some(sink) = sink {
                sink.write_all(bytes).context("writing binary stdout")?;
                continue;
            }
            on_chunk(*stream, bytes);
            match stream {
                Stream::Stdout => {
                    ensure!(stdout.len() + n <= STDOUT_LIMIT, "stdout exceeds 1 MiB");
                    stdout.extend_from_slice(bytes);
                }
                Stream::Stderr => {
                    tail.drain(..(tail.len() + n).saturating_sub(STDERR_LIMIT));
                    tail.extend(bytes);
                }
            }
        }
    }
}

fn retry(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
    )
}

fn pipe(handle: &impl AsRawFd, events: i16) -> io::Result<libc::pollfd> {
    let fd = handle.as_raw_fd();
    // SAFETY: fresh, exclusively owned pipe ends with no other status flags.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(libc::pollfd {
        fd,
        events,
        revents: 0,
    })
}

fn observe_exit(pid: u32) -> io::Result<Option<(Instant, bool)>> {
    // SAFETY: WNOWAIT observes this child's exit without releasing its PID for reuse.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        if libc::waitid(libc::P_PID, pid as _, &mut info, flags) < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        } else if info.si_pid() != 0 {
            return Ok(Some((
                Instant::now(),
                info.si_code == libc::CLD_EXITED && info.si_status() == 0,
            )));
        }
        Ok(None)
    }
}
