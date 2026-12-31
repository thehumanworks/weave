//! One explicit foreground session. Enrollment is local to this process.
//! Reloading a changed file, installing jobs and auto-approving are deliberately
//! outside this path. Every admitted event uses the usual persisted scheduler.
mod consent;
mod feedback;
mod http;
mod runner;

use std::{
    path::PathBuf,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use crate::output::Output;
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use weave::{
    recovery::delivery::{Admission, Delivery, Refused},
    trigger::{
        Source, Trigger,
        clock::Clock,
        minute_now,
        schedule::{Schedule, utc_label},
    },
};

#[derive(clap::Args)]
#[command(
    after_long_help = "By default this prints a preview and exits. Use --confirm for a foreground terminal question or --approve with the exact preview digest. Read the workflow before approving. Processes use your permissions. Webhooks require a private 32–128 character URL-safe bearer on piped stdin. Only local loopback HTTP is supported. Ctrl+C stops intake and cancels running tasks. No jobs are installed."
)]
pub struct Options {
    /// Trusted regular file under the working directory. No links.
    file: PathBuf,
    /// ID from 'weave triggers FILE'.
    trigger: String,
    #[command(flatten)]
    bounds: Bounds,
    /// Arm the exact selection reviewed locally. Webhooks read one bearer from stdin.
    #[arg(long, value_name = "DIGEST")]
    approve: Option<String>,
    /// Review and arm here. Type the displayed code on your foreground terminal.
    #[arg(long, conflicts_with = "approve")]
    confirm: bool,
    /// Write a JSON preview or one JSON object per foreground event.
    #[arg(long)]
    pub json: bool,
}

#[derive(clap::Args, Serialize)]
struct Bounds {
    /// Webhook port on 127.0.0.1. Omit or use 0 for an assigned port.
    #[arg(long)]
    port: Option<u16>,
    /// Maximum admitted runs in this session (1–1000).
    #[arg(long,default_value_t=100,value_parser=clap::value_parser!(u16).range(1..=1000))]
    max_runs: u16,
    /// Wall time per run, in seconds (1–3600).
    #[arg(long,default_value_t=300,value_parser=clap::value_parser!(u16).range(1..=3600))]
    timeout: u16,
    /// Maximum simultaneous forward steps (1–8).
    #[arg(long,short,default_value_t=crate::cli::DEFAULT_JOBS,value_parser=clap::value_parser!(u8).range(1..=8))]
    jobs: u8,
}

fn reviewed(options: &mut Options, source: &Source, trigger: &Trigger) -> Result<Value> {
    match trigger {
        Trigger::Webhook { .. } => {
            options.bounds.port.get_or_insert(0);
        }
        Trigger::Schedule { .. } => ensure!(
            options.bounds.port.is_none(),
            "--port applies only to webhooks"
        ),
    }
    let (cwd, _, path) = source.scope.context();
    let state = source.scope.state_path()?;
    let plan = source
        .workflow
        .validate()
        .and_then(|p| {
            p.check_at(Some(path))?;
            Ok(p)
        })
        .map_err(|_| anyhow::anyhow!("workflow preflight failed · check with weave validate"))?;
    let bytes = Sha256::digest(source.bytes());
    let frozen = serde_json::to_vec(&(
        "weave listen v1",
        source.scope.context(),
        &state,
        &options.trigger,
        &options.bounds,
        bytes.as_slice(),
    ))?;
    let approval = crate::hex(&Sha256::digest(frozen));
    let mut view = serde_json::to_value(&options.bounds)?;
    view["approval"] = json!(approval);
    view["snapshot"] = json!(crate::hex(&bytes));
    view["workspace"] = json!(cwd);
    view["source"] = json!(path);
    view["state"] = json!(state);
    view["trigger"] = json!(trigger);
    view["effects"] = json!(plan.effects());
    view["steps"] = json!(plan.len());
    let timing = trigger.preview(minute_now())?;
    if let Some(route) = timing.route {
        view["route"] = json!(route);
    } else {
        view["next_utc"] = json!(timing.next_utc);
    }
    Ok(view)
}

fn limit(view: &Value, key: &str, noun: &str) -> String {
    let count = &view[key];
    let suffix = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{suffix}")
}

fn description(view: &Value) -> Result<String> {
    use std::fmt::Write as _;
    let mut body = String::new();
    let text = |v: &Value| crate::output::label(v.as_str().unwrap_or("").as_ref());
    let t = &view["trigger"];
    writeln!(body, "Preview · {} {}", text(&t["kind"]), text(&t["id"]))?;
    writeln!(
        body,
        "Workflow  {}\nWorkspace {}\nJournal   {}",
        text(&view["source"]),
        text(&view["workspace"]),
        text(&view["state"])
    )?;
    if let Some(times) = view["next_utc"].as_array() {
        writeln!(body, "UTC rule  {}", text(&t["cron"]))?;
        for time in times {
            writeln!(body, "  {}", text(time))?;
        }
    } else {
        let port = if view["port"] == 0 {
            "assigned".into()
        } else {
            view["port"].to_string()
        };
        writeln!(
            body,
            "POST {} · 127.0.0.1 · port {port}\nPrivate bearer from stdin",
            text(&view["route"])
        )?;
    }
    if let Some(input) = t["input"].as_str() {
        writeln!(
            body,
            "Saved event → {input}\nThe journal keeps the event. The file keeps your sample."
        )?;
    } else {
        writeln!(body, "No event passed. Uses saved input samples.")?;
    }
    writeln!(
        body,
        "At most {}\n{} · {} s per run · {}",
        limit(view, "max_runs", "run"),
        limit(view, "jobs", "job"),
        view["timeout"],
        limit(view, "steps", "step")
    )?;
    for (kind, count) in view["effects"].as_object().unwrap() {
        writeln!(body, "  {kind} × {count}")?;
    }
    writeln!(
        body,
        "One active triggered run per source. No backlog.\nRead the trusted file first. Shells and agents use your permissions."
    )?;
    Ok(body)
}

fn arm(
    options: &Options,
    source: &Source,
    trigger: &Trigger,
    review: &Value,
    stop: &Arc<AtomicBool>,
) -> Result<(Intake<Schedule>, weave::recovery::JournalPin)> {
    if matches!(trigger, Trigger::Webhook { .. }) {
        use std::io::IsTerminal as _;
        ensure!(
            !std::io::stdin().is_terminal(),
            "pipe a private webhook bearer on stdin, outside the workflow"
        );
    }
    let terminal = if options.confirm {
        Some(consent::Terminal::confirm(review, stop)?)
    } else {
        None
    };
    // Trigger and bounds are already immutable. Recheck the changing
    // inputs after the prompt, the bearer pipe and the database wait.
    let check = || -> Result<()> {
        ensure!(
            !stop.load(Ordering::Acquire)
                && source.current()
                && Some(source.scope.state_path()?.as_path())
                    == review["state"].as_str().map(std::path::Path::new),
            "selection changed before start"
        );
        if let Some(local) = &terminal {
            local.check(stop)?;
        }
        Ok(())
    };
    let budget = |limit| match &terminal {
        Some(tty) => tty.remaining(limit),
        None => Ok(limit),
    };
    check()?;
    let intake = match trigger {
        Trigger::Schedule { cron, .. } => Intake::Schedule(Schedule::parse(cron)?),
        Trigger::Webhook { id, .. } => {
            let bearer = http::secret(stop, budget(Duration::from_secs(10))?)?;
            check()?;
            Intake::Webhook(http::Server::bind(
                options.bounds.port.unwrap(),
                id,
                bearer,
            )?)
        }
    };
    check()?;
    let (pin, _) = runner::bounded(stop, budget(Duration::from_secs(6))?, |cancel| {
        source.scope.pin_journal(cancel)
    });
    let pin = pin.context("cannot select local journal")?;
    check()?;
    ensure!(pin.current(), "selection changed before start");
    Ok((intake, pin))
}

pub fn open(mut options: Options) -> Result<ExitCode> {
    ensure!(
        std::env::var_os("WEAVE_RUN_ID").is_none(),
        "cannot start a trigger listener from a saved run"
    );
    let source = Source::open(&options.file)?;
    let trigger = source
        .workflow
        .triggers
        .iter()
        .find(|t| t.id() == options.trigger)
        .context("unknown trigger · check weave triggers FILE")?;
    let review = reviewed(&mut options, &source, trigger)?;
    if let Some(digest) = &options.approve {
        ensure!(
            review["approval"] == digest.as_str(),
            "stale approval · preview the exact workflow, trigger and options again"
        );
    } else if !options.confirm {
        if options.json {
            crate::write_json(&review)?;
        } else {
            println!(
                "{}Use --confirm here, or repeat this command with\n--approve {}",
                description(&review)?,
                review["approval"].as_str().unwrap()
            );
        }
        return Ok(ExitCode::SUCCESS);
    }
    let stop = crate::interrupt_flag()?;
    let (intake, pin) = match arm(&options, &source, trigger, &review, &stop) {
        Err(_) if stop.load(Ordering::Acquire) => return Ok(ExitCode::from(130)),
        result => result?,
    };
    let mut session = Session {
        source: &source,
        pin,
        options: &options,
        stop,
        output: Output::foreground(!options.json)?,
        feedback: feedback::Feedback::default(),
        active: None,
        accepted: 0,
        changed: false,
    };
    let result = supervise(&mut session, intake, trigger);
    // A diagnostic on the same full terminal could block forever or
    // splice a partial frame. Report output loss by exit status alone.
    if result.is_err() && (session.output.pending() || session.output.disconnected()) {
        return Ok(ExitCode::from(2));
    }
    result
}

fn supervise(
    session: &mut Session<'_>,
    intake: Intake<Schedule>,
    trigger: &Trigger,
) -> Result<ExitCode> {
    let mut result = session.listen(intake, trigger);
    // Stop accepting immediately, but keep supervising the last worker
    // through completion. A lost reader or signal still cancels that run.
    while result.is_ok() && session.active.as_ref().is_some_and(|w| !w.done()) {
        if let Err(err) = session.check_output() {
            result = Err(err);
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    if result.is_err() {
        session.stop.store(true, Ordering::Release);
    }
    session.join()?;
    let (reason, code) = result?;
    let (reason, code) = if session.stop.load(Ordering::Acquire) {
        ("signal", ExitCode::from(130))
    } else {
        (reason, code)
    };
    let mut stopped = json!({"event":"stopped","reason":reason,"admitted":session.accepted});
    if session.feedback.counts != feedback::Counts::default() {
        stopped["webhook"] = json!(session.feedback.counts);
    }
    let mut totals = session.feedback.changes();
    if !totals.is_empty() {
        totals.push('\n');
    }
    session.event(stopped, format!("{totals}Stopped · {reason}"))?;
    while session.output.pending() {
        session.output.flush()?;
        thread::sleep(Duration::from_millis(10));
    }
    Ok(code)
}

enum Intake<C> {
    Schedule(C),
    Webhook(http::Server),
}

impl Intake<Schedule> {
    // Start the clock only after journal selection and all approval waits.
    // Its watermark also determines the dates advertised by ready.
    fn start(self, minute: i64) -> Intake<Clock> {
        match self {
            Self::Schedule(schedule) => Intake::Schedule(Clock::new(schedule, minute)),
            Self::Webhook(server) => Intake::Webhook(server),
        }
    }
}

#[test]
fn first_offer_and_ready_dates_share_the_post_wait_minute() {
    // The journal opened across the epoch in either direction. A delayed
    // first poll need not equal the minute printed in the ready message.
    let prepared = || Intake::Schedule(Schedule::parse("59,0,2,3 * * * *").unwrap());
    for (start, dates, missed) in [(0, [2, 3, 59], None), (-1, [0, 2, 3], Some(0))] {
        let Intake::Schedule(mut clock) = prepared().start(start) else {
            unreachable!()
        };
        assert_eq!(clock.next_utc(), dates.map(utc_label));
        assert_eq!(clock.observe(start), Default::default());
        let first = clock.observe(2);
        assert_eq!((first.missed, first.offer), (missed, Some(2)));
        assert_eq!(clock.observe(2), Default::default());
    }
}

struct Session<'a> {
    source: &'a Source,
    pin: weave::recovery::JournalPin,
    options: &'a Options,
    stop: Arc<AtomicBool>,
    output: Output,
    feedback: feedback::Feedback,
    active: Option<runner::Worker>,
    accepted: u16,
    changed: bool,
}

impl Session<'_> {
    fn check_output(&mut self) -> Result<()> {
        self.output.flush()?;
        ensure!(!self.output.disconnected(), "foreground output closed");
        Ok(())
    }

    fn event(&mut self, message: Value, text: String) -> Result<()> {
        if self.options.json {
            self.output.send(message)?;
        } else {
            self.output.line(text.into_bytes())?;
        }
        Ok(())
    }

    fn join(&mut self) -> Result<()> {
        if let Some(worker) = self.active.take() {
            let (id, result, timed_out) = worker.finish();
            let status = result.as_ref().map(|s| s.label()).unwrap_or("inspect");
            let timing = if timed_out { " · timed out" } else { "" };
            let label = if self.output.narrow() {
                format!("{status}{timing}\nRun {id}")
            } else {
                format!("{status}{timing}\nweave show {id}")
            };
            self.event(
                json!({"event":"finished","run_id":id,"status":status,"timed_out":timed_out}),
                label,
            )?;
            ensure!(result.is_ok(), "run {id} stopped · inspect the saved run");
        }
        Ok(())
    }

    fn listen(
        &mut self,
        prepared: Intake<Schedule>,
        trigger: &Trigger,
    ) -> Result<(&'static str, ExitCode)> {
        let mut intake = prepared.start(minute_now());
        let (ready, label) = match &intake {
            Intake::Webhook(server) => {
                let url = server.url();
                (
                    json!({"event":"ready","trigger":trigger.id(),"url":url}),
                    format!("POST {url}"),
                )
            }
            Intake::Schedule(clock) => {
                let times = clock.next_utc();
                (
                    json!({"event":"ready","trigger":trigger.id(),"next_utc":times}),
                    format!("{} · next {}", trigger.id(), times[0]),
                )
            }
        };
        self.event(
            ready,
            format!("Armed · {label}\nCtrl+C stops and cancels the active run"),
        )?;
        let mut check = Instant::now();
        loop {
            if self.stop.load(Ordering::Acquire) {
                return Ok(("signal", ExitCode::from(130)));
            }
            self.check_output()?;
            if self.active.as_ref().is_some_and(runner::Worker::done) {
                self.join()?;
            }
            if self.accepted >= self.options.bounds.max_runs {
                return Ok(("limit", ExitCode::SUCCESS));
            }
            if check.elapsed() >= Duration::from_millis(400) {
                self.changed |= !self.pin.current() || !self.source.current();
                check = Instant::now();
            }
            if self.changed {
                return Ok(("changed", ExitCode::from(2)));
            }
            match &mut intake {
                Intake::Schedule(clock) => {
                    let tick = clock.observe(minute_now());
                    if let Some(first) = tick.missed {
                        self.event(
                            json!({"event":"missed","first":first,"reason":"clock_jump"}),
                            format!("Skipped time from {} · no backfill", utc_label(first)),
                        )?;
                    }
                    if let Some(m) = tick.offer {
                        let result = self.offer(Delivery::schedule(m))?;
                        self.announce(&result)?;
                        if let Outcome::Declined(r) = result {
                            let why = reason(&r);
                            self.event(
                                json!({"event":"missed","unix_minute":m,"reason":why}),
                                format!("Skipped {} · {why}", utc_label(m)),
                            )?;
                        }
                    }
                }
                Intake::Webhook(server) => {
                    if !self.options.json {
                        self.feedback.notify(&mut self.output)?;
                    }
                    if let Some((client, delivery)) = server.receive()? {
                        let result = self.offer(delivery)?;
                        client.respond(&result);
                        self.feedback.record(&result);
                        self.announce(&result)?;
                        continue;
                    }
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn offer(&mut self, delivery: Delivery) -> Result<Outcome> {
        ensure!(
            self.accepted < self.options.bounds.max_runs,
            "session limit reached"
        );
        let current =
            || !self.stop.load(Ordering::Acquire) && self.pin.current() && self.source.current();
        if !current() {
            self.changed = true;
            return Ok(Outcome::Unavailable);
        }
        let (result, _) = runner::bounded(&self.stop, Duration::from_secs(6), |cancel| {
            self.source.scope.admit(
                &self.source.workflow,
                &self.options.trigger,
                delivery,
                cancel,
                || {
                    // Waiting for a journal writer can outlast our reader.
                    ensure!(!self.output.disconnected(), "foreground output closed");
                    if !current() {
                        self.changed = true;
                        anyhow::bail!("selection changed")
                    }
                    if self.active.is_some() {
                        return Err(Refused::Busy.into());
                    }
                    Ok(())
                },
            )
        });
        match result {
            Ok(Admission::Pending(run)) => {
                self.accepted += 1;
                let id = run.id().to_owned();
                self.active = Some(runner::Worker::start(
                    *run,
                    &self.options.bounds,
                    self.stop.clone(),
                )?);
                Ok(Outcome::Accepted(id))
            }
            Ok(Admission::Refused(reason)) => Ok(Outcome::Declined(reason)),
            Err(_) => {
                self.changed |= !current();
                Ok(Outcome::Unavailable)
            }
        }
    }

    // Webhook senders get the admission result before terminal output.
    fn announce(&mut self, outcome: &Outcome) -> Result<()> {
        match outcome {
            Outcome::Accepted(id) => self.event(
                json!({"event":"accepted","run_id":id,"admitted":self.accepted}),
                format!("Run {id}"),
            ),
            Outcome::Unavailable => self.event(
                json!({"event":"unavailable"}),
                "Admission unavailable · check the file, journal and preflight".into(),
            ),
            Outcome::Declined(_) => Ok(()),
        }
    }
}

enum Outcome {
    Accepted(String),
    Declined(Refused),
    Unavailable,
}

fn reason(refusal: &Refused) -> &'static str {
    match refusal {
        Refused::Busy => "busy",
        Refused::Full => "receipt_limit",
        Refused::Conflict => "conflict",
        Refused::Existing(_) => "duplicate",
        Refused::Missed => "clock_changed",
    }
}
