//! Newline-delimited stdio transport. Keep the reader independent of the
//! bounded worker so cancellation never waits for a running workflow.
mod analysis;
mod edit;
mod envelope;
mod history;
use crate::output::{self, MAX_FRAME};
mod proposal;
mod run;
pub use proposal::approve;
pub(crate) use proposal::operator;
mod tools;
mod wire;

use std::{
    io::{self, BufRead, Read},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::Value;
use tools::{Reply, failure};
use wire::{Message, Session};

enum Event {
    Frame(Vec<u8>),
    Oversize,
    End,
    Progress(String),
    Done(Reply),
}

fn read_lines(tx: &SyncSender<Event>) -> io::Result<()> {
    let mut input = io::stdin().lock();
    loop {
        let mut line = Vec::new();
        let n = input
            .by_ref()
            .take(MAX_FRAME as u64 + 1)
            .read_until(b'\n', &mut line)?;
        let event = if line.last() == Some(&b'\n') {
            Event::Frame(line)
        } else if n > MAX_FRAME {
            input.skip_until(b'\n')?;
            Event::Oversize
        } else {
            // EOF in the middle of a frame must never dispatch a partial operation.
            return Ok(());
        };
        if tx.send(event).is_err() {
            return Ok(());
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cause {
    Live,
    Cancelled,
    Timeout,
}

struct Active {
    id: Value,
    modern: bool,
    control: Control,
    cause: Cause,
    mutating: bool,
    progress: Option<Value>,
    sequence: u32,
}

impl Active {
    fn cancel(&mut self) {
        self.cause = Cause::Cancelled;
        self.control.stop();
    }

    fn expire(&mut self) {
        if self.cause == Cause::Live && Instant::now() >= self.control.deadline {
            self.cause = Cause::Timeout;
            self.control.stop();
        }
    }

    fn finish(self, reply: Reply) -> Option<Value> {
        let result = match self.cause {
            Cause::Cancelled => return None,
            Cause::Live => reply,
            Cause::Timeout => {
                let mut error = failure(
                    "timed_out",
                    "The request reached its wall time limit.",
                    "Check the current file or saved run before authorizing more work. Effects may have occurred.",
                );
                let view = match &reply {
                    Ok(v) | Err(v) => v,
                };
                for field in ["run_id", "revision", "status"] {
                    if let Some(v) = view.get(field) {
                        error[field] = v.clone();
                    }
                }
                Err(error)
            }
        };
        Some(wire::tool_result(&self.id, self.modern, result))
    }
}

#[derive(Clone)]
struct Control {
    cancel: Arc<AtomicBool>,
    deadline: Instant,
    progress: Option<SyncSender<Event>>,
}

impl Control {
    fn observe(&self, update: weave::engine::Update<'_>) {
        use weave::engine::Update;
        if let Some(sender) = &self.progress
            && self.active()
        {
            let message = match update {
                Update::Run(id) => format!("Run {id}"),
                Update::Status(step, rec) => format!("{step} {}", rec.state.label()),
                Update::Chunk(..) => return,
            };
            // An observer must never block the scheduler or expose process output.
            let _ = sender.try_send(Event::Progress(message));
        }
    }

    fn active(&self) -> bool {
        !self.cancel.load(Ordering::Acquire) && Instant::now() < self.deadline
    }

    fn stop(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    fn check(&self) -> Result<(), Value> {
        if self.active() {
            Ok(())
        } else {
            Err(failure(
                "cancelled",
                "The request was stopped.",
                "Check the current result before proposing another action.",
            ))
        }
    }
}

#[derive(clap::Args, Clone)]
pub struct Options {
    /// Pin a single name. Otherwise tools select a .json file here (default workflow.json).
    #[arg(long, value_name = "NAME")]
    file: Option<String>,
    /// Check text only, or inspect without proposals when combined with --file or --history.
    #[arg(long, conflicts_with_all = ["allow_edit", "allow_run"])]
    read_only: bool,
    /// Limit changes to locally approved creates and edits unless --allow-run is also set.
    #[arg(long)]
    allow_edit: bool,
    /// Show redacted history for selected files in this working directory.
    #[arg(long)]
    history: bool,
    /// Limit changes to locally approved runs unless --allow-edit is also set.
    #[arg(long)]
    allow_run: bool,
    #[command(flatten)]
    limits: run::Limits,
}

impl Options {
    fn workspace(&self) -> bool {
        self.file.is_none() && (!self.read_only || self.history)
    }

    fn permits(&self, name: &str) -> bool {
        if let Some(pin) = &self.file {
            return pin == name;
        }
        self.workspace()
            && name.len() <= 255
            && name.ends_with(".json")
            && !name.starts_with(['.', '-'])
            && !name.contains(['/', '\\'])
            && !name.contains(char::is_control)
    }

    fn select(&self, file: &tools::FileArg) -> Result<String, Value> {
        let requested = file.0.as_deref();
        let name = self
            .file
            .as_deref()
            .or(requested)
            .unwrap_or("workflow.json");
        if (self.file.is_some() && requested.is_some()) || !self.permits(name) {
            return Err(failure(
                "file_scope",
                "The name is outside this server's file selection.",
                "Use a direct, nonhidden .json name in the working directory, up to 255 bytes. Omit file when the server pins a name.",
            ));
        }
        Ok(name.to_owned())
    }

    // Two names can have the same base. Echo the effective selection when
    // clients can choose, without disclosing a locally configured pin.
    fn identify(&self, file: &str, mut view: Value) -> Value {
        if self.workspace() {
            view["file"] = Value::from(file);
        }
        view
    }
}

struct Server {
    options: Options,
    session: Session,
    active: Option<Active>,
    tx: SyncSender<Event>,
    output: Option<output::Output>,
    closing: bool,
}

impl Server {
    fn shutdown(&mut self, eof: bool) {
        self.closing = true;
        if let Some(job) = &mut self.active
            && (!eof || job.mutating)
        {
            job.cancel();
        }
    }

    fn disconnect(&mut self) {
        self.output = None;
        self.shutdown(false);
    }

    fn send(&mut self, value: Value) {
        if let Some(out) = &mut self.output
            && out.send(value).is_err()
        {
            self.disconnect();
        }
    }

    fn handle(&mut self, event: Event) -> io::Result<()> {
        let message = match event {
            Event::End => {
                self.shutdown(true);
                return Ok(());
            }
            Event::Done(reply) => {
                let job = self.active.take().expect("one outstanding worker");
                if let Some(result) = job.finish(reply) {
                    self.send(result);
                }
                return Ok(());
            }
            Event::Progress(message) => {
                if let Some(job) = &mut self.active
                    && job.cause == Cause::Live
                    && let Some(token) = &job.progress
                    && let Some(out) = &mut self.output
                {
                    job.sequence += 1;
                    let notice = wire::progress(token, job.sequence, message);
                    if out.progress(notice).is_err() {
                        self.disconnect();
                    }
                }
                return Ok(());
            }
            _ if self.closing => return Ok(()),
            Event::Frame(frame) => self.session.decode(&frame, &self.options),
            Event::Oversize => {
                Message::Send(wire::error(&Value::Null, -32600, "Frame exceeds 2 MiB"))
            }
        };
        match message {
            Message::Ignore => {}
            Message::Cancel(id) => {
                if let Some(job) = &mut self.active
                    && job.id == id
                {
                    job.cancel();
                }
            }
            Message::Send(value) => self.send(value),
            Message::Call {
                id,
                modern,
                tool,
                args,
                progress,
            } => {
                if let Some(job) = &self.active {
                    if job.id == id {
                        self.send(wire::error(
                            &Value::Null,
                            -32600,
                            "Duplicate active request ID",
                        ));
                    } else {
                        self.send(wire::tool_result(&id,modern,Err(failure(
                            "busy","Another tool call is in progress.",
                            "Retry after a short delay. A cancelled call may still be stopping."))));
                    }
                    return Ok(());
                }
                let seconds = if matches!(tool, tools::Tool::Execute) {
                    self.options.limits.timeout
                } else {
                    10
                };
                let control = Control {
                    cancel: Arc::new(AtomicBool::new(false)),
                    deadline: Instant::now() + Duration::from_secs(seconds.into()),
                    progress: progress.as_ref().map(|_| self.tx.clone()),
                };
                let sender = self.tx.clone();
                let options = self.options.clone();
                let worker = control.clone();
                thread::Builder::new()
                    .name("weave-mcp".into())
                    .stack_size(8 * 1024 * 1024)
                    .spawn(move || {
                        let reply =
                            std::panic::catch_unwind(|| tool.call(&args, &options, &worker))
                                .unwrap_or_else(|_| {
                                    Err(failure(
                                        "internal_error",
                                        "The request stopped unexpectedly.",
                                        "Inspect the current file or journal before retrying.",
                                    ))
                                });
                        let _ = sender.send(Event::Done(reply));
                    })?;
                self.active = Some(Active {
                    id,
                    modern,
                    control,
                    cause: Cause::Live,
                    mutating: tool.mutating(&self.options),
                    progress,
                    sequence: 0,
                });
            }
        }
        Ok(())
    }
}

pub fn serve(mut options: Options) -> anyhow::Result<()> {
    let child = std::env::var_os("WEAVE_RUN_ID").is_some();
    anyhow::ensure!(
        !options.allow_run || !child,
        "a workflow child cannot enable recursive MCP runs"
    );
    // An explicit allowlist keeps the original restricted client configurations.
    if !options.read_only && !options.allow_edit && !options.allow_run {
        options.allow_edit = true;
        options.allow_run = !child;
    }
    let interrupted = crate::interrupt_flag()?;
    let output = output::Output::new()?;
    let (tx, rx) = mpsc::sync_channel(8);
    let reader = tx.clone();
    thread::spawn(move || {
        let _ = read_lines(&reader);
        let _ = reader.send(Event::End);
    });
    let mut server = Server {
        options,
        tx,
        session: Session::default(),
        active: None,
        output: Some(output),
        closing: false,
    };
    loop {
        if interrupted.load(Ordering::Relaxed) {
            server.shutdown(false);
        }
        if let Some(out) = &mut server.output
            && (out.disconnected() || out.flush().is_err())
        {
            server.disconnect();
        }
        let pending = server.output.as_ref().is_some_and(output::Output::pending);
        if server.closing && server.active.is_none() && !pending {
            break;
        }
        // Use a shorter wakeup when draining a partially written pipe. Check
        // deadlines on every event as well, including under continuous input.
        let wait = Duration::from_millis(if pending { 2 } else { 20 });
        let event = rx.recv_timeout(wait);
        if let Some(job) = &mut server.active {
            job.expire();
        }
        if let Ok(event) = event {
            server.handle(event)?;
        }
    }
    Ok(())
}
