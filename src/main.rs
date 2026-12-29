use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};
use weave::{document::Document, layout, model::Workflow};

#[derive(Parser)]
#[command(version, about)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check a complete workflow, including every reusable definition. Never executes it.
    Validate { file: PathBuf },
    /// Persist missing canvas positions, preserving existing positions and wiring.
    Layout { file: PathBuf },
    /// Print the machine-readable JSON Schema for version 1.
    Schema,
}

fn main() -> Result<()> {
    match Args::parse().command {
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
    Ok(())
}
