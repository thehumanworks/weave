//! Portable, inert entry points. A trigger grants no authority to run.
//! All three surfaces use the same checks and UTC calendar.
pub mod clock;
pub mod schedule;
mod source;
pub use source::Source;

use std::{
    collections::BTreeSet,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{
    model::{Primitive, Task, Workflow},
    plan::identifier,
};
use anyhow::{Result, ensure};
use schedule::Schedule;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const MAX_TRIGGERS: usize = 16;

/// Each foreground listener selects one trigger by its stable ID.
/// An optional input names a top-level JSON input. A manual run uses
/// the saved sample, a triggered run replaces it with an event object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Trigger {
    /// Five numeric UTC fields. No backlog or local time changes.
    Schedule {
        #[schemars(regex(pattern = r"^[a-zA-Z_][a-zA-Z0-9_-]{0,63}$"))]
        id: String,
        #[schemars(length(min = 1, max = 256))]
        cron: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(regex(pattern = r"^[a-zA-Z_][a-zA-Z0-9_-]{0,63}$"))]
        input: Option<String>,
    },
    /// Authenticated JSON POST to /hooks/{id} on the loopback interface.
    Webhook {
        #[schemars(regex(pattern = r"^[a-zA-Z_][a-zA-Z0-9_-]{0,63}$"))]
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(regex(pattern = r"^[a-zA-Z_][a-zA-Z0-9_-]{0,63}$"))]
        input: Option<String>,
    },
}

impl Trigger {
    pub fn id(&self) -> &str {
        match self {
            Self::Schedule { id, .. } | Self::Webhook { id, .. } => id,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Schedule { .. } => "schedule",
            Self::Webhook { .. } => "webhook",
        }
    }

    pub fn input(&self) -> Option<&str> {
        match self {
            Self::Schedule { input, .. } | Self::Webhook { input, .. } => input.as_deref(),
        }
    }

    pub fn set_input(&mut self, node: Option<String>) {
        match self {
            Self::Schedule { input, .. } | Self::Webhook { input, .. } => *input = node,
        }
    }

    pub fn preview(&self, minute: i64) -> Result<Preview<'_>> {
        let mut view = Preview {
            trigger: self,
            next_utc: vec![],
            route: None,
        };
        match self {
            Self::Schedule { cron, .. } => {
                view.next_utc = Schedule::parse(cron)?.next_utc(minute);
            }
            Self::Webhook { id, .. } => view.route = Some(format!("/hooks/{id}")),
        }
        Ok(view)
    }
}

#[derive(Serialize)]
pub struct Preview<'a> {
    #[serde(flatten)]
    pub trigger: &'a Trigger,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub next_utc: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
}

pub fn minute_now() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(elapsed) => (elapsed.as_secs() / 60) as i64,
        Err(earlier) => -(earlier.duration().as_nanos().div_ceil(60_000_000_000) as i64),
    }
}

/// Only fixed explanations and indices cross the remote diagnostic boundary.
#[derive(Debug)]
pub struct Problem {
    pub index: usize,
    pub field: &'static str,
    pub hint: &'static str,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "trigger {} · {} · {}",
            self.index + 1,
            self.field,
            self.hint
        )
    }
}

impl std::error::Error for Problem {}

pub(crate) fn check(workflow: &Workflow) -> Result<()> {
    ensure!(
        workflow.triggers.len() <= MAX_TRIGGERS,
        Problem {
            index: MAX_TRIGGERS,
            field: "triggers",
            hint: "Keep at most 16 triggers."
        }
    );
    let mut names = BTreeSet::new();
    for (index, trigger) in workflow.triggers.iter().enumerate() {
        let problem = |field, hint| Problem { index, field, hint };
        ensure!(
            identifier(trigger.id()).is_ok(),
            problem(
                "id",
                "Use a letter or _ first, then letters, digits, _ or -. Limit the ID to 64 characters."
            )
        );
        ensure!(
            names.insert(trigger.id()),
            problem("id", "Choose a unique trigger ID.")
        );
        if let Trigger::Schedule { cron, .. } = trigger {
            Schedule::parse(cron).map_err(|e| {
                e.context(problem(
                    "cron",
                    "Use five UTC fields, for example 0 9 * * 1-5.",
                ))
            })?;
        }
        if let Some(name) = trigger.input() {
            ensure!(
                identifier(name).is_ok()
                    && matches!(
                        workflow.node(name).map(|n| &n.task),
                        Some(Task::Primitive(Primitive::JsonInput { .. }))
                    ),
                problem(
                    "input",
                    "Select a direct, top-level JSON input (no preset) or clear Event input."
                )
            );
        }
    }
    Ok(())
}
