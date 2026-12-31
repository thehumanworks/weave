//! Scoped journal projections. Input values, instructions, provider responses,
//! file paths, error text and logs stay in the private local journal.
use std::path::Path;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};
use weave::recovery::{RunScope, Saved, Summary};

use super::{
    Options,
    proposal::selected,
    tools::{FileArg, Reply, failure},
};

fn page_size() -> usize {
    32
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Runs {
    #[serde(default)]
    #[schemars(skip)]
    file: FileArg,
    #[serde(default)]
    #[schemars(range(max = 4096))]
    offset: usize,
    #[serde(default = "page_size")]
    #[schemars(range(min = 1, max = 64))]
    limit: usize,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Run {
    #[serde(default)]
    #[schemars(skip)]
    file: FileArg,
    #[schemars(regex(pattern = "^[0-9a-f]{16}$"))]
    run_id: String,
    #[serde(default)]
    #[schemars(range(max = 256))]
    offset: usize,
    #[serde(default = "page_size")]
    #[schemars(range(min = 1, max = 64))]
    limit: usize,
}

fn bad_args() -> Value {
    failure(
        "invalid_arguments",
        "Invalid run request.",
        "Use the run_id from weave_runs for one run, and a page size of 1–64.",
    )
}

pub fn unavailable() -> Value {
    failure(
        "run_unavailable",
        "Cannot inspect that run in this scope.",
        "Use weave_runs in the original working directory. Inspect larger records locally.",
    )
}

pub fn scope(file: &str) -> Result<RunScope, Value> {
    selected(file)?;
    RunScope::new(Path::new(file)).map_err(|_| unavailable())
}

fn summary(info: &Summary) -> Value {
    let mut row = json!({"run_id":info.run_id,"revision":info.revision,"status":info.status,"created":info.created});
    if let Some(trigger) = &info.trigger {
        row["trigger"] = json!(trigger);
    }
    row
}

pub fn list(options: &Options, args: &RawValue) -> Reply {
    let Runs {
        file,
        offset,
        limit,
    } = serde_json::from_str(args.get()).map_err(|_| bad_args())?;
    let file = options.select(&file)?;
    if offset > 4096 || !(1..=64).contains(&limit) {
        return Err(bad_args());
    }
    let runs = scope(&file)?
        .list(offset, limit + 1)
        .map_err(|_| unavailable())?;
    let mut view = json!({"runs":runs.iter().take(limit).map(summary).collect::<Vec<_>>()});
    if runs.len() > limit {
        if offset + limit <= 4096 {
            view["next_offset"] = json!(offset + limit);
        } else {
            view["truncated"] = json!(true);
        }
    }
    Ok(options.identify(&file, view))
}

pub fn show(options: &Options, args: &RawValue) -> Reply {
    let Run {
        file,
        run_id,
        offset,
        limit,
    } = serde_json::from_str(args.get()).map_err(|_| bad_args())?;
    if offset > 256 || !(1..=64).contains(&limit) {
        return Err(bad_args());
    }
    let file = options.select(&file)?;
    let saved = scope(&file)?.show(&run_id).map_err(|_| unavailable())?;
    Ok(options.identify(&file, describe(&saved, offset, limit)))
}

pub fn describe(saved: &Saved, offset: usize, limit: usize) -> Value {
    let mut view = summary(&saved.info);
    view["step_count"] = json!(saved.plan.len());
    view["can_retry"] = json!(saved.can_retry(None));
    view["can_rollback"] = json!(saved.can_rollback());
    view["uncompensated"] = json!(saved.report.uncompensated);
    // Preserve the run ID and outcome after a real effect. Long package paths
    // repeat at every port. Stop at a step boundary, leaving room for the
    // envelope fields and the optional run_incomplete diagnostic.
    let mut remaining = super::wire::MAX_RESULT - 2048;
    if view.to_string().len() > remaining {
        view["uncompensated"] = Value::Null;
        view["uncompensated_count"] = json!(saved.report.uncompensated.len());
    }
    remaining -= view.to_string().len();
    let mut steps = Vec::new();
    for i in offset..saved.plan.len().min(offset + limit) {
        let mut step = saved.describe_steps(i, 1).pop().expect("in bounds");
        let size = step.to_string().len() + 1;
        if size > remaining {
            if steps.is_empty() {
                // Ensure the next page always advances even if a single step
                // has too many alternatives to explain over this transport.
                step = json!({"id":step["id"], "attempt":step["attempt"],
                    "status":step["status"], "details_truncated":true});
                steps.push(step);
            }
            break;
        }
        steps.push(step);
        remaining -= size;
    }
    if offset + steps.len() < saved.plan.len() {
        view["next_offset"] = json!(offset + steps.len());
    }
    view["steps"] = Value::Array(steps);
    view
}
