mod cli;
mod key;
mod ui;

use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use anyhow::{Context, Result, ensure};
use clap::Parser;
use cli::{Cli, Command, Recovery, Workers};
use serde::Serialize;
use weave::{
    document::{self, Document},
    engine::{Record, Report, State, Update},
    layout,
    model::{OnFailure, Workflow},
    plan::Plan,
    recovery::{self, Action, Preview, Resolution, Saved, Status, Summary},
};

fn main() -> ExitCode {
    let args = match Cli::try_parse() {
        Ok(args) => args,
        Err(err) if err.use_stderr() => {
            if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("key")) {
                // Clap normally echoes unrecognized arguments, which may contain a secret.
                eprintln!(
                    "Use weave key set, status or remove. Supply a key via the prompt or stdin."
                );
            } else {
                eprint!("{}", printable(&err.to_string()));
            }
            return ExitCode::from(2);
        }
        Err(help) => help.exit(),
    };
    let command = args.command.unwrap_or_else(|| Command::Edit {
        file: "workflow.json".into(),
        text: false,
        mobile: false,
        workers: Workers {
            jobs: cli::DEFAULT_JOBS,
        },
    });
    let json = command.json();
    match dispatch(command) {
        Ok(code) => code,
        Err(err) => {
            let error = format!("{err:#}");
            if json {
                println!(
                    "{}",
                    serde_json::json!({"success":false, "error":error, "outputs":{}, "nodes":{}})
                );
            } else {
                eprintln!("weave: {}", printable(&error));
            }
            ExitCode::from(2)
        }
    }
}

fn printable(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\n' | '\t' => c,
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => '�',
            _ if c.is_control() => '�',
            _ => c,
        })
        .collect()
}

fn write_json(value: &impl Serialize) -> Result<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, value)?;
    writeln!(out)?;
    Ok(())
}

fn interrupt_flag() -> Result<Arc<AtomicBool>> {
    let flag = Arc::new(AtomicBool::new(false));
    let signal = flag.clone();
    ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))?;
    Ok(flag)
}

fn dispatch(command: Command) -> Result<ExitCode> {
    match command {
        Command::Key { operation } => key::run(operation)?,
        Command::Edit {
            file,
            text,
            mobile,
            workers,
        } => ui::edit(
            &file,
            text,
            mobile,
            workers.jobs.into(),
            interrupt_flag()?.as_ref(),
        )?,
        Command::Run {
            file,
            workers,
            json,
            ephemeral,
        } => {
            let workflow = Document::open(&file)?.workflow;
            let cancel = interrupt_flag()?;
            let jobs = workers.jobs.into();
            if ephemeral {
                let plan = workflow.validate()?;
                let report = plan.run_at(Some(&file), jobs, &cancel, observe(json))?;
                if json {
                    write_json(&report)?;
                } else {
                    results(&report, &plan)?;
                }
                return Ok(exit(report.success, &cancel));
            }
            let saved = recovery::start(&file, &workflow, jobs, &cancel, observe(json))?;
            return finish(&saved, json, false, &cancel);
        }
        Command::Runs { file, json } => {
            let runs = recovery::list(file.as_deref())?;
            if json {
                write_json(&runs)?;
            } else if runs.is_empty() {
                eprintln!("No saved runs.");
            } else {
                for run in runs {
                    println!("{}", summary(&run));
                }
            }
        }
        Command::Show {
            id,
            workflow,
            history,
            json,
        } => {
            if history {
                let events = recovery::history(&id)?;
                if json {
                    write_json(&events)?;
                } else {
                    for event in events {
                        println!(
                            "r{}  {}  {}",
                            event.revision,
                            printable(&event.action),
                            printable(&event.phase)
                        );
                        record(&event.step, &event.record);
                    }
                }
            } else {
                let saved = recovery::show(&id)?;
                if workflow {
                    io::stdout().write_all(&document::encode(&saved.workflow)?)?;
                } else {
                    inspect(&saved, json)?;
                }
            }
        }
        Command::Retry {
            recovery,
            from,
            all,
        } => {
            let action = if all {
                Action::Fresh
            } else {
                Action::Retry(from)
            };
            return recover(recovery, action);
        }
        Command::Resume(options) => return recover(options, Action::Resume),
        Command::Rollback(options) => return recover(options, Action::Rollback),
        Command::Resolve {
            id,
            step,
            revision,
            failed,
            output,
            undone,
            json,
        } => {
            let decision = if let Some(path) = output {
                Resolution::Output(path)
            } else if undone {
                Resolution::Undone
            } else {
                ensure!(failed, "specify --failed, --output FILE or --undone");
                Resolution::Failed
            };
            inspect(&recovery::resolve(&id, revision, &step, decision)?, json)?;
        }
        Command::Forget(target) => {
            recovery::forget(&target.id, target.revision)?;
            if target.json {
                write_json(&serde_json::json!({"success":true, "run_id":target.id}))?;
            } else {
                eprintln!("Forgot run {}", printable(&target.id));
            }
        }
        Command::Validate { file } => {
            let doc = Document::open(&file)?;
            let plan = doc.workflow.validate()?;
            plan.check_at(Some(&file))?;
            println!(
                "Valid · {} nodes · {} steps",
                doc.workflow.nodes.len(),
                plan.len()
            );
        }
        Command::Layout { file } => {
            let mut doc = Document::open(&file)?;
            doc.workflow.draft()?;
            if layout::place_missing(&mut doc.workflow) {
                doc.save()?;
            }
        }
        Command::Schema => {
            println!(
                "{}",
                serde_json::to_string_pretty(&schemars::schema_for!(Workflow))?
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn recover(options: Recovery, action: Action) -> Result<ExitCode> {
    let cli::Target { id, revision, json } = options.target;
    if options.dry_run {
        let preview = recovery::preview(&id, revision, &action)?;
        if json {
            write_json(&preview)?;
        } else {
            describe(&preview, &action);
        }
        return Ok(ExitCode::SUCCESS);
    }
    let cancel = interrupt_flag()?;
    let rollback = matches!(action, Action::Rollback);
    let saved = recovery::execute(
        &id,
        revision,
        action,
        options.workers.jobs.into(),
        &cancel,
        observe(json),
    )?;
    finish(&saved, json, rollback, &cancel)
}

fn observe(json: bool) -> impl Fn(Update<'_>) + Sync {
    move |event| {
        if json {
            return;
        }
        match event {
            Update::Run(id) => eprintln!("Run {}", printable(id)),
            Update::Status(id, record) => {
                eprintln!("[{}] {}", record.state.label(), printable(id));
                if let Some(routes) = record.routing_summary() {
                    eprintln!("{}", printable(&routes));
                }
                if let Some(error) = record.state.error() {
                    eprintln!("  {}", printable(error));
                    if !record.stderr.is_empty() {
                        eprintln!("{}", printable(&record.stderr));
                    }
                }
            }
            Update::Chunk(..) => {}
        }
    }
}

fn finish(saved: &Saved, json: bool, rollback: bool, cancel: &AtomicBool) -> Result<ExitCode> {
    if json {
        write_json(saved)?;
    } else {
        if rollback {
            outputs(&saved.report.rollback, "rollback:");
        } else {
            results(&saved.report, &saved.plan)?;
        }
        eprintln!("{}", summary(&saved.info));
        guidance(saved);
    }
    let success = if rollback {
        saved.info.status == Status::RolledBack
    } else {
        saved.report.success
    };
    Ok(exit(success, cancel))
}

fn exit(success: bool, cancel: &AtomicBool) -> ExitCode {
    if cancel.load(Ordering::Relaxed) {
        ExitCode::from(130)
    } else if success {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn results(report: &Report, plan: &Plan) -> Result<()> {
    if report.results.is_empty() {
        for id in plan.default_display_steps() {
            output(id, &report.nodes[id], "");
        }
        return Ok(());
    }
    let pipe = !io::stdout().is_terminal();
    if !report.success && pipe {
        // Do not send partial or already compensated results down a pipe.
        return Ok(());
    }
    // Count only active explicit results. An all-skipped set must never fall
    // back to publishing intermediate data.
    let active = report
        .results
        .iter()
        .filter(|id| report.nodes[*id].state.value().is_some())
        .collect::<Vec<_>>();
    if let [id] = active.as_slice()
        && pipe
    {
        if let Some(text) = report.nodes[*id].state.output() {
            let mut out = io::stdout().lock();
            out.write_all(text.as_bytes())
                .and_then(|()| out.flush())
                .context("writing result to stdout")?;
        }
    } else {
        for id in active {
            output(id, &report.nodes[id], "");
        }
    }
    Ok(())
}

fn outputs(records: &BTreeMap<String, Record>, prefix: &str) {
    for (node, record) in records {
        output(node, record, prefix);
    }
}

fn output(node: &str, record: &Record, prefix: &str) {
    if let Some(value) = record.state.value() {
        println!(
            "── {prefix}{}\n{}",
            printable(node),
            printable(&value.display()).trim_end_matches('\n')
        );
    }
}

fn summary(info: &Summary) -> String {
    format!(
        "{}  revision {}  {}  created {}  {}",
        printable(&info.run_id),
        info.revision,
        info.status.label(),
        info.created,
        printable(&info.source.to_string_lossy())
    )
}

fn record(step: &str, record: &Record) {
    println!(
        "── {}  {}  attempt {}  {} ms",
        printable(step),
        record.state.label(),
        record.attempt,
        record.elapsed_ms
    );
    if let Some(routes) = record.routing_summary() {
        println!("{}", printable(&routes));
    }
    if let Some(error) = record.state.error() {
        println!("  {}", printable(error));
    }
    if !record.stderr.is_empty() {
        println!(
            "stderr: {}",
            printable(&record.stderr).trim_end_matches('\n')
        );
    }
    if let Some(output) = record.state.value() {
        println!("{}", printable(&output.display()).trim_end_matches('\n'));
    }
}

fn inspect(saved: &Saved, json: bool) -> Result<()> {
    if json {
        return write_json(saved);
    }
    println!("{}", summary(&saved.info));
    println!(
        "Working directory: {}",
        printable(&saved.info.cwd.to_string_lossy())
    );
    for (step, forward) in &saved.report.nodes {
        record(step, forward);
    }
    for (step, undo) in &saved.report.rollback {
        record(&format!("rollback:{step}"), undo);
    }
    guidance(saved);
    Ok(())
}

fn guidance(saved: &Saved) {
    let id = printable(&saved.info.run_id);
    let revision = saved.info.revision;
    if !saved.report.uncompensated.is_empty() {
        eprintln!(
            "Uncompensated (no hook): {}",
            printable(&saved.report.uncompensated.join(", "))
        );
    }
    for (records, success) in [
        (&saved.report.nodes, "--output FILE"),
        (&saved.report.rollback, "--undone"),
    ] {
        if let Some((step, _)) = records
            .iter()
            .find(|(_, r)| matches!(r.state, State::Unknown))
        {
            eprintln!(
                "Check that orphaned processes stopped and verify their effects before resolving."
            );
            let resolve = format!(
                "weave resolve {id} {} --revision {revision}",
                printable(step)
            );
            eprintln!("If it succeeded, use {resolve} {success}");
            eprintln!("If it failed, use {resolve} --failed");
            return;
        }
    }
    if let Some(step) = saved.failed_hook() {
        eprintln!("Check for partial effects before repeating a failed hook.");
        eprintln!(
            "Only if you verified the undo completed, use weave resolve {id} {} --revision {revision} --undone",
            printable(step)
        );
    }
    if matches!(
        saved.info.status,
        Status::Interrupted | Status::Cancelled | Status::Failed
    ) && let Err(error) = saved.plan.check_inputs()
    {
        eprintln!("Cannot start more steps. {}", printable(&error.to_string()));
        return;
    }
    let next = match saved.info.status {
        Status::Interrupted => "resume",
        Status::Cancelled | Status::Failed if saved.can_retry(None) => "retry",
        Status::Cancelled | Status::Failed => {
            eprintln!(
                "Execution limit reached. Inspect the step limits, then edit the workflow and start a new run."
            );
            return;
        }
        Status::RollbackFailed | Status::RollbackInterrupted => "rollback",
        _ => return,
    };
    eprintln!("Preview with weave {next} {id} --revision {revision} --dry-run");
}

fn describe(preview: &Preview, action: &Action) {
    println!(
        "Dry run of {} at revision {}",
        printable(&preview.run_id),
        preview.revision
    );
    println!("Workflow: {}", printable(&preview.source.to_string_lossy()));
    println!(
        "Working directory: {}",
        printable(&preview.cwd.to_string_lossy())
    );
    match action {
        Action::Fresh => {
            println!("A new run will start without saved outputs and may repeat effects.")
        }
        Action::Rollback => {
            println!("Rollback will prevent further forward steps in this run.");
            if let Some(step) = &preview.retrying_undo {
                println!(
                    "This repeats a failed hook for {}. If its effect already happened, verify it with weave resolve {} {} --revision {} --undone instead.",
                    printable(step),
                    printable(&preview.run_id),
                    printable(step),
                    preview.revision
                );
            }
        }
        Action::Retry(_) => println!(
            "Retry will reuse successful outputs. Failed and cancelled commands may have left effects."
        ),
        Action::Resume => println!("Resume will start only previously unstarted steps."),
    }
    for (label, steps) in [
        ("Execute", &preview.execute),
        ("Keep", &preview.kept),
        ("Still failed or cancelled", &preview.retained_failures),
        ("Stop pending", &preview.skipped),
        ("Blocked", &preview.blocked),
        ("Uncompensated", &preview.uncompensated),
    ] {
        if !steps.is_empty() {
            println!("{label}: {}", printable(&steps.join(", ")));
        }
    }
    for step in &preview.execute {
        if let Some(command) = preview.commands.get(step) {
            println!(
                "── {}\n{}",
                printable(&command.heading(step)),
                printable(&command.instruction)
            );
        }
    }
    if !matches!(action, Action::Rollback) && preview.on_failure == OnFailure::Rollback {
        println!(
            "On a new failure, successful steps with hooks roll back in reverse dependency order."
        );
        for (step, command) in &preview.undo_if_failed {
            println!("── rollback:{}\n{}", printable(step), printable(command));
        }
    }
}
