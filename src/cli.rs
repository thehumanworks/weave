use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use crate::store::Store;

pub const DEFAULT_JOBS: u8 = 4;

#[derive(Parser)]
#[command(
    version,
    about,
    bin_name = "weave",
    after_help = "Without a command, edit workflow.json.
Use --global with a name to share workflows across working directories.
Try weave create --global review --from review.json and weave run --global review.
Saved runs include commands, logs and outputs.
Set WEAVE_STATE_DIR to choose a private journal directory.
Retry, resume and rollback require the original working directory.
Use --dry-run to preview these actions."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Args)]
pub struct Workers {
    /// Limit concurrent forward steps. Rollback is always serial.
    #[arg(short, long, default_value_t = DEFAULT_JOBS, value_parser = clap::value_parser!(u8).range(1..=32))]
    pub jobs: u8,
}

#[derive(Args)]
pub struct Target {
    /// Saved run ID from 'weave runs'.
    pub id: String,
    /// Require this run revision from 'weave show'.
    #[arg(long, value_name = "N")]
    pub revision: Option<u64>,
    /// Write one machine-readable result.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct Recovery {
    #[command(flatten)]
    pub target: Target,
    /// Preview the saved commands and affected steps without running them.
    #[arg(long)]
    pub dry_run: bool,
    #[command(flatten)]
    pub workers: Workers,
}

#[derive(Subcommand)]
pub enum Command {
    /// Serve MCP over stdio. Create, edit and run workflows with local approval.
    ///
    /// Start in your workflow directory. Each save or run requires one grant
    /// via weave approve or P in the editor. Shells and agents run with your
    /// permissions and may affect files outside this directory.
    Mcp(crate::mcp::Options),
    /// Review an MCP proposal here or press P in the editor. No grant by default.
    Approve {
        /// Proposal ID returned by the server.
        proposal: String,
        /// Permit this exact proposal once. This does not perform the action.
        #[arg(long, conflicts_with = "revoke")]
        yes: bool,
        /// Permanently discard a pending or unused proposal.
        #[arg(long)]
        revoke: bool,
    },
    /// Manage the OpenAI credential for model decisions. No key is needed for If.
    Key {
        #[command(subcommand)]
        operation: crate::key::Operation,
    },
    /// Create a blank workflow or copy a draft without replacing an existing file.
    Create {
        file: PathBuf,
        /// Copy this local workflow instead of starting empty.
        #[arg(long)]
        from: Option<PathBuf>,
        #[command(flatten)]
        store: Store,
    },
    /// List workflows in the current directory or the global store.
    List {
        #[command(flatten)]
        store: Store,
        /// Write a JSON array of workflow names.
        #[arg(long)]
        json: bool,
    },
    /// Delete a workflow file. Its saved runs remain available.
    Remove {
        file: PathBuf,
        #[command(flatten)]
        store: Store,
    },
    /// Open or create a workflow. Press S on a blank board for built-in starters.
    /// Use T for triggers and P for MCP proposals.
    Edit {
        #[arg(default_value = "workflow.json")]
        file: PathBuf,
        #[command(flatten)]
        store: Store,
        /// Skip the Kitty probe and use text graphics.
        #[arg(long)]
        text: bool,
        /// Start in the vertical, touch-friendly workflow view.
        #[arg(long)]
        mobile: bool,
        #[command(flatten)]
        workers: Workers,
    },
    /// Preview UTC occurrences and local webhook routes. Does not arm a listener.
    Triggers {
        file: PathBuf,
        #[command(flatten)]
        store: Store,
        /// Include the delivery blocking this file and ten recent trigger runs.
        #[arg(long)]
        activity: bool,
        /// Write the inert configuration and next three UTC occurrences.
        #[arg(long)]
        json: bool,
    },
    /// Preview one trigger. Use --confirm to review and arm it in the foreground.
    Listen(crate::listen::Options),
    /// Check a complete workflow, including reusable definitions. Never executes it.
    Validate {
        file: PathBuf,
        #[command(flatten)]
        store: Store,
    },
    /// Run a trusted workflow here and save its snapshot, logs and outputs.
    Run {
        file: PathBuf,
        #[command(flatten)]
        store: Store,
        /// Skip the journal. Disables recovery and requires on_failure = keep.
        #[arg(long)]
        ephemeral: bool,
        /// Write one machine-readable report, including failures.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        workers: Workers,
    },
    /// List saved runs, newest first. Optionally filter by workflow path.
    Runs {
        file: Option<PathBuf>,
        #[command(flatten)]
        store: Store,
        /// Write an array of run summaries.
        #[arg(long)]
        json: bool,
    },
    /// Inspect a saved run, its revision and its results.
    Show {
        /// Saved run ID from 'weave runs'.
        id: String,
        /// Export the workflow as it was when the run started.
        #[arg(long, conflicts_with = "history")]
        workflow: bool,
        /// Show each recorded change in revision order.
        #[arg(long)]
        history: bool,
        /// Inspect named inputs for one expanded forward step, including saved values.
        #[arg(long, value_name = "STEP", conflicts_with_all = ["workflow", "history"])]
        inputs: Option<String>,
        /// Write the report, workflow, inputs or history as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Retry failed or cancelled steps and their dependants from the saved workflow.
    Retry {
        #[command(flatten)]
        recovery: Recovery,
        /// Limit retry to a step or package and its dependants.
        #[arg(long, value_name = "STEP_OR_PACKAGE", conflicts_with = "all")]
        from: Option<String>,
        /// Start a separate run of the entire snapshot. May repeat side effects.
        #[arg(long)]
        all: bool,
    },
    /// Continue unstarted steps after an interruption. Resolve unknowns first.
    Resume(Recovery),
    /// Run or continue compensation hooks in reverse dependency order.
    ///
    /// Hooks receive the original successful output on stdin. Starting rollback
    /// ends forward execution for this run. Steps without hooks stay in effect.
    Rollback(Recovery),
    /// Resolve an unknown attempt or confirm a failed hook took effect. Launches nothing.
    ///
    /// First verify that the orphaned process and its children have stopped.
    /// Check their actual effects before recording a result.
    #[command(group(clap::ArgGroup::new("decision").required(true).args(["failed", "output", "undone"])))]
    Resolve {
        /// Saved run ID from 'weave runs'.
        id: String,
        /// Unknown step ID from 'weave show', without the rollback: prefix.
        step: String,
        /// Current revision from 'weave show'.
        #[arg(long, value_name = "N")]
        revision: u64,
        /// Mark a step or hook failed. A later retry can repeat its effects.
        #[arg(long)]
        failed: bool,
        /// Supply the exact output file. For a Decision, supply the full Decisions
        /// response or the If boolean. Text and JSON must be UTF-8, at most 1 MiB.
        #[arg(long, value_name = "FILE")]
        output: Option<PathBuf>,
        /// Confirm an interrupted or failed hook actually completed its work.
        #[arg(long)]
        undone: bool,
        /// Write the updated run report.
        #[arg(long)]
        json: bool,
    },
    /// Delete an inactive run and its history. Leaves external effects in place.
    Forget(Target),
    /// Persist missing canvas positions, preserving existing positions and wiring.
    Layout {
        file: PathBuf,
        #[command(flatten)]
        store: Store,
    },
    /// Print the machine-readable JSON Schema for version 1.
    Schema,
}

impl Command {
    pub fn json(&self) -> bool {
        match self {
            Self::List { json, .. }
            | Self::Run { json, .. }
            | Self::Triggers { json, .. }
            | Self::Runs { json, .. }
            | Self::Show { json, .. }
            | Self::Resolve { json, .. } => *json,
            Self::Retry { recovery, .. } | Self::Resume(recovery) | Self::Rollback(recovery) => {
                recovery.target.json
            }
            Self::Forget(target) => target.json,
            Self::Listen(options) => options.json,
            Self::Mcp(_)
            | Self::Approve { .. }
            | Self::Key { .. }
            | Self::Create { .. }
            | Self::Remove { .. }
            | Self::Edit { .. }
            | Self::Validate { .. }
            | Self::Layout { .. }
            | Self::Schema => false,
        }
    }
}

#[test]
fn reject_ambiguous_recovery_commands() {
    for args in [
        "weave retry id --all --from step",
        "weave resolve id step --failed",
        "weave resolve id step --revision 7",
        "weave resolve id step --revision 7 --failed --output file",
        "weave resolve id step --revision 7 --failed --undone",
        "weave resolve id step --revision 7 --output file --undone",
    ] {
        assert!(
            Cli::try_parse_from(args.split_whitespace()).is_err(),
            "{args}"
        );
    }
}
