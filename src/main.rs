mod ui;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use anyhow::Result;
use clap::{Parser, Subcommand};
use weave::{document::Document, engine::Update, layout, model::Workflow};

#[derive(Parser)]
#[command(version, about)]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Open or create a workflow on the interactive canvas.
    Edit {
        #[arg(default_value = "workflow.json")]
        file: PathBuf,
        /// Skip the Kitty probe and use text graphics.
        #[arg(long)]
        text: bool,
        /// Limit concurrent subprocesses.
        #[arg(short, long, default_value_t=4, value_parser=clap::value_parser!(u8).range(1..=32))]
        jobs: u8,
    },
    /// Check a complete workflow, including every reusable definition. Never executes it.
    Validate { file: PathBuf },
    /// Run a trusted workflow in the current working directory.
    Run {
        file: PathBuf,
        /// Write one machine-readable report, including failures.
        #[arg(long)]
        json: bool,
        /// Limit concurrent subprocesses.
        #[arg(short, long, default_value_t=4, value_parser=clap::value_parser!(u8).range(1..=32))]
        jobs: u8,
    },
    /// Persist missing canvas positions, preserving existing positions and wiring.
    Layout { file: PathBuf },
    /// Print the machine-readable JSON Schema for version 1.
    Schema,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let command = args.command.unwrap_or_else(|| Command::Edit {
        file: "workflow.json".into(),
        text: false,
        jobs: 4,
    });
    let json = matches!(command, Command::Run { json: true, .. });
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
        .map(|c| {
            if c.is_control() && c != '\n' && c != '\t' {
                '�'
            } else {
                c
            }
        })
        .collect()
}

fn interrupt_flag() -> Result<Arc<AtomicBool>> {
    let flag = Arc::new(AtomicBool::new(false));
    let signal = flag.clone();
    ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))?;
    Ok(flag)
}

fn dispatch(command: Command) -> Result<ExitCode> {
    match command {
        Command::Edit { file, text, jobs } => {
            ui::edit(&file, text, jobs.into(), interrupt_flag()?.as_ref())?
        }
        Command::Run { file, jobs, json } => {
            let plan = Document::open(&file)?.workflow.validate()?;
            let cancel = interrupt_flag()?;
            let report = plan.run(jobs.into(), &cancel, |event| {
                if !json && let Update::Status(id, record) = event {
                    eprintln!("[{}] {}", record.state.label(), id);
                    if let Some(error) = record.state.error() {
                        eprintln!("  {}", printable(error));
                        if !record.stderr.is_empty() {
                            eprintln!("{}", printable(&record.stderr));
                        }
                    }
                }
            });
            if json {
                serde_json::to_writer(std::io::stdout().lock(), &report)?;
                println!();
            } else {
                for (node, record) in &report.nodes {
                    if let Some(value) = record.state.output() {
                        println!("── {node}\n{}", printable(value).trim_end_matches('\n'));
                    }
                }
            }
            if cancel.load(Ordering::Relaxed) {
                return Ok(ExitCode::from(130));
            }
            if !report.success {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Validate { file } => {
            let doc = Document::open(&file)?;
            let plan = doc.workflow.validate()?;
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
