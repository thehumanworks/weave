//! Admission for the existing journal and scheduler. A new run uses the
//! selected file. A repair always uses a particular saved revision.
use std::{io::Write, path::Path};

use anyhow::Result;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use weave::{
    document,
    model::Workflow,
    plan::Plan,
    recovery::{self, Refusal, Review, RunScope},
};

use super::{
    Control, Options, history,
    proposal::{self, Action, Ticket, base, fingerprint, safe_json, selected, stale, unavailable},
    tools::{FileArg, Reply, failure},
};

#[derive(clap::Args, Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// Maximum simultaneous forward steps in an approved run.
    #[arg(long, default_value_t = 4, value_parser=clap::value_parser!(u8).range(1..=8))]
    jobs: u8,
    /// Wall time in seconds for one approved execution, including preflight.
    #[arg(long, default_value_t=45, value_parser=clap::value_parser!(u16).range(1..=900))]
    pub timeout: u16,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Start {
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    file: FileArg,
    /// The exact base from weave_workflow.
    #[schemars(regex(pattern = "^[a-f0-9]{64}$"))]
    base: String,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum RepairKind {
    Retry,
    Resume,
    Rollback,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Repair {
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    file: FileArg,
    #[schemars(regex(pattern = "^[0-9a-f]{16}$"))]
    run_id: String,
    #[schemars(range(min = 1))]
    revision: u64,
    action: RepairKind,
    /// Optional retry scope. Leave absent for all failed branches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 2048))]
    from: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum Request {
    Start(Start),
    Repair(Repair),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    request: Request,
    limits: Limits,
    snapshot: String,
}

enum Prepared {
    Start(Box<Workflow>, Plan),
    Repair(Box<Review>),
}

fn bad_args() -> Value {
    failure(
        "invalid_arguments",
        "Invalid preview request.",
        "Supply base for a new run. For recovery use run_id, revision and action. Only retry takes from.",
    )
}

fn stale_revision() -> Value {
    failure(
        "stale_revision",
        "The selected saved run changed.",
        "Read the latest revision with weave_run and request a new preview.",
    )
}

fn file_scope() -> Value {
    failure(
        "file_scope",
        "The workflow uses native data files outside this grant.",
        "Validate and run it locally. Selecting a workflow never grants access to its data paths.",
    )
}

fn recovery_refused() -> Value {
    failure(
        "recovery_refused",
        "That recovery is unavailable or the revision changed.",
        "Inspect the saved run, retry scope, remaining attempts and possible unknown effects locally.",
    )
}

fn graph_error() -> Value {
    failure(
        "invalid_graph",
        "This graph cannot run.",
        "Inspect weave_workflow diagnostics, fix the graph and request another preview.",
    )
}

fn snapshot(workflow: &Workflow) -> Result<String, Value> {
    let bytes = document::encode(workflow).map_err(|_| graph_error())?;
    Ok(fingerprint(&bytes))
}

impl Request {
    fn prepare(&self, file: &str) -> Result<Prepared, Value> {
        match self {
            Self::Start(request) => {
                let doc = selected(file)?;
                if base(&doc) != request.base {
                    return Err(stale());
                }
                let plan = doc.workflow.validate().map_err(|_| graph_error())?;
                if plan.uses_files() {
                    return Err(file_scope());
                }
                plan.check_at(Some(Path::new(file)))
                    .map_err(|_| graph_error())?;
                Ok(Prepared::Start(Box::new(doc.workflow), plan))
            }
            Self::Repair(request) => {
                let action = match request.action {
                    RepairKind::Retry
                        if request
                            .from
                            .as_ref()
                            .is_none_or(|s| !s.is_empty() && s.len() <= 2048) =>
                    {
                        recovery::Action::Retry(request.from.clone())
                    }
                    RepairKind::Resume if request.from.is_none() => recovery::Action::Resume,
                    RepairKind::Rollback if request.from.is_none() => recovery::Action::Rollback,
                    _ => return Err(bad_args()),
                };
                let scope = history::scope(file)?;
                let reviewed = scope.review(&request.run_id, request.revision, action)
                    .map_err(|reason|match reason {
                        Refusal::Stale => stale_revision(),
                        Refusal::Unavailable => history::unavailable(),
                        Refusal::NativeFiles => file_scope(),
                        Refusal::CannotRecover => recovery_refused(),
                        Refusal::UnknownEffects => failure(
                            "unknown_effects",
                            "Some effects remain uncertain.",
                            "Verify that orphaned processes have stopped and reconcile each unknown outcome with weave resolve locally.",
                        ),
                    })?;
                Ok(Prepared::Repair(Box::new(reviewed)))
            }
        }
    }
}

impl Prepared {
    fn workflow(&self) -> &Workflow {
        match self {
            Self::Start(workflow, _) => workflow,
            Self::Repair(reviewed) => reviewed.workflow(),
        }
    }

    fn fingerprint(&self) -> Result<String, Value> {
        match self {
            Self::Start(workflow, _) => snapshot(workflow),
            Self::Repair(reviewed) => Ok(crate::hex(reviewed.evidence())),
        }
    }

    fn summary(&self) -> Value {
        match self {
            Self::Start(workflow, plan) => json!({
                "execute":plan.step_ids().collect::<Vec<_>>(), "on_failure": workflow.on_failure,
                "conditional":plan.conditional_steps().collect::<Vec<_>>(),
            }),
            Self::Repair(reviewed) => {
                let preview = reviewed.preview();
                let mut view = json!({
                    "run_id":preview.run_id, "revision":preview.revision, "execute":preview.execute,
                    "conditional":preview.conditional,
                    "on_failure":preview.on_failure,"kept":preview.kept,"blocked":preview.blocked,
                    "skipped":preview.skipped,"retained_failures":preview.retained_failures,
                    "uncompensated":preview.uncompensated,"retrying_undo":preview.retrying_undo,
                    "undo_if_failed":preview.undo_if_failed.keys().collect::<Vec<_>>(),
                });
                if let Some(origin) = &preview.trigger {
                    view["trigger"] = json!(origin);
                }
                view
            }
        }
    }
}

pub fn preview(args: &RawValue, options: &Options, control: &Control, repair: bool) -> Reply {
    let request = if repair {
        Request::Repair(serde_json::from_str(args.get()).map_err(|_| bad_args())?)
    } else {
        Request::Start(serde_json::from_str(args.get()).map_err(|_| bad_args())?)
    };
    let file = match &request {
        Request::Start(start) => options.select(&start.file)?,
        Request::Repair(repair) => options.select(&repair.file)?,
    };
    let prepared = request.prepare(&file)?;
    let mut view = options.identify(&file, prepared.summary());
    view["preflight"] = json!("passed");
    view["limits"] = json!(options.limits);
    view["request"] = json!(request);
    if options.allow_run {
        let intent = Intent {
            request,
            limits: options.limits,
            snapshot: prepared.fingerprint()?,
        };
        proposal::submit(&file, Action::Execute(intent), control, view)
    } else {
        Ok(view)
    }
}

impl Intent {
    pub(super) fn summary(&self) -> (super::operator::Kind, String) {
        use super::operator::Kind;
        match &self.request {
            Request::Start(_) => {
                let Limits { jobs, timeout } = self.limits;
                let unit = if jobs == 1 { "job" } else { "jobs" };
                (Kind::Run, format!("{jobs} {unit} {timeout}s"))
            }
            Request::Repair(repair) => (
                match repair.action {
                    RepairKind::Retry => Kind::Retry,
                    RepairKind::Resume => Kind::Resume,
                    RepairKind::Rollback => Kind::Rollback,
                },
                repair.run_id.chars().take(8).collect(),
            ),
        }
    }

    fn recheck(&self, file: &str) -> Result<Prepared, Value> {
        let prepared = self.request.prepare(file)?;
        if prepared.fingerprint()? != self.snapshot {
            return Err(unavailable());
        }
        Ok(prepared)
    }

    pub fn review(&self, file: &str, out: &mut impl Write) -> Result<()> {
        let prepared = self.recheck(file).map_err(proposal::local)?;
        match &self.request {
            Request::Start(_) => writeln!(out, "Start a new run")?,
            Request::Repair(repair) => {
                writeln!(out, "Recover saved snapshot {}", safe_json(repair)?)?
            }
        }
        writeln!(
            out,
            "Up to {} workers · {} s",
            self.limits.jobs, self.limits.timeout
        )?;
        writeln!(
            out,
            "Shells and agents can modify files or contact providers. Charges and external effects are possible."
        )?;
        writeln!(out, "Snapshot {}", self.snapshot)?;
        let workflow = prepared.workflow();
        for (name, definition) in &workflow.definitions {
            writeln!(out, "Definition {name}  {}", safe_json(definition)?)?;
        }
        for node in &workflow.nodes {
            writeln!(out, "{}  {}", node.id, safe_json(&node.task)?)?;
            if let Some(max) = node.max_steps {
                writeln!(out, "  max_steps {max}")?;
            }
        }
        for edge in &workflow.edges {
            writeln!(out, "  {} → {}", edge.from, edge.to)?;
        }
        for region in &workflow.loops {
            writeln!(out, "Loop {}", safe_json(region)?)?;
        }
        writeln!(out, "Plan {}", safe_json(&prepared.summary())?)?;
        if let Prepared::Repair(reviewed) = prepared {
            let preview = reviewed.preview();
            for id in &preview.execute {
                let verb = if preview.conditional.contains(id) {
                    "May run"
                } else {
                    "Run"
                };
                writeln!(out, "{verb} {id}  {}", safe_json(&preview.commands[id])?)?;
            }
        }
        Ok(())
    }
}

pub fn execute(args: &RawValue, options: &Options, control: &Control) -> Reply {
    let ticket = Ticket::requested(options, args)?;
    let file = ticket.file().to_owned();
    let Action::Execute(intent) = ticket.action() else {
        return Err(unavailable());
    };
    if options.limits != intent.limits
        || (matches!(intent.request, Request::Repair(_)) && !options.history)
    {
        return Err(unavailable());
    }
    let prepared = intent.recheck(&file)?;
    let rollback = matches!(
        &prepared,
        Prepared::Repair(reviewed) if reviewed.rollback()
    );
    let scope = RunScope::new(Path::new(&file)).map_err(|_| unavailable())?;
    let jobs = usize::from(intent.limits.jobs);
    let source = match &intent.request {
        Request::Start(request) => Some(request.base.clone()),
        Request::Repair(_) => None,
    };
    ticket.consume(control)?;
    let observe = |update: weave::engine::Update<'_>| control.observe(update);
    let result = match prepared {
        Prepared::Start(workflow, _) => {
            // Waiting for a competing claim could have allowed a human save.
            if Some(base(&selected(&file)?)) != source {
                return Err(stale());
            }
            control.check()?;
            scope.start(
                &workflow,
                jobs,
                &control.cancel,
                || {
                    control.check().map_err(proposal::local)?;
                    let doc = selected(&file).map_err(proposal::local)?;
                    anyhow::ensure!(Some(base(&doc)) == source, "workflow changed");
                    Ok(())
                },
                observe,
            )
        }
        Prepared::Repair(reviewed) => scope.execute(*reviewed, jobs, &control.cancel, observe),
    };
    let saved=result.map_err(|_|failure("execution_stopped",
        "Execution could not start or complete. This approval was spent.",
        "Inspect run history for a changed revision or uncertain effects before requesting any further action."))?;
    let mut view = options.identify(&file, history::describe(&saved, 0, 32));
    if saved.operation_succeeded(rollback) {
        Ok(view)
    } else {
        view["code"] = json!("run_incomplete");
        view["message"] = json!("The approved run did not succeed.");
        view["hint"] =
            json!("Inspect the saved steps and any unknown effects before previewing recovery.");
        Err(view)
    }
}
