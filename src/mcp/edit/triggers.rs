//! Change named definitions without moving unrelated entries. The graph's
//! regular validator checks the final calendar, binding and entry count.
use std::{collections::BTreeSet, io::Write};

use anyhow::Result;
use serde::{Deserialize, Deserializer, Serialize, de::Error};
use serde_json::{Value, value::RawValue};
use unicode_width::UnicodeWidthStr;
use weave::{document, terminal::Size, trigger::Trigger};

use super::{Edit, failure, safe_json};

/// Apply the v1 structural checks before serde can turn a positional
/// array into an internally tagged definition (including during updates).
pub(super) fn definitions<'de, D: Deserializer<'de>>(reader: D) -> Result<Vec<Trigger>, D::Error> {
    let list = Box::<RawValue>::deserialize(reader)?;
    let v1 = format!(
        r#"{{"version":1,"nodes":[],"edges":[],"triggers":{}}}"#,
        list.get()
    );
    Ok(document::parse(v1.as_bytes())
        .map_err(D::Error::custom)?
        .triggers)
}

#[derive(Serialize)]
struct Update {
    before: Trigger,
    after: Trigger,
}

#[derive(Default, Serialize)]
pub(super) struct Changes {
    added_triggers: Vec<Trigger>,
    updated_triggers: Vec<Update>,
    removed_triggers: Vec<Trigger>,
}

impl Edit {
    pub(super) fn change_triggers(&self, current: &mut Vec<Trigger>) -> Result<Changes, Value> {
        let mut touched = BTreeSet::new();
        let mut unique = |id: &str, field, index| {
            if touched.insert(id.to_owned()) {
                Ok(())
            } else {
                Err(problem(
                    field,
                    index,
                    "Mention each trigger ID only once across all changes.",
                ))
            }
        };
        let mut changes = Changes::default();
        for (i, t) in self.update_triggers.iter().enumerate() {
            unique(t.id(), "update_triggers", i)?;
            let old = current
                .iter_mut()
                .find(|item| item.id() == t.id())
                .ok_or_else(|| {
                    problem(
                        "update_triggers",
                        i,
                        "Use an existing ID or add a new trigger.",
                    )
                })?;
            if old == t {
                return Err(problem("update_triggers", i, "Omit unchanged triggers."));
            }
            changes.updated_triggers.push(Update {
                before: std::mem::replace(old, t.clone()),
                after: t.clone(),
            });
        }
        for (i, id) in self.remove_triggers.iter().enumerate() {
            unique(id, "remove_triggers", i)?;
            let index = current.iter().position(|t| t.id() == id).ok_or_else(|| {
                problem(
                    "remove_triggers",
                    i,
                    "Remove an existing trigger ID from weave_workflow.",
                )
            })?;
            changes.removed_triggers.push(current.remove(index));
        }
        for (i, t) in self.add_triggers.iter().enumerate() {
            unique(t.id(), "add_triggers", i)?;
            if current.iter().any(|old| old.id() == t.id()) {
                return Err(problem(
                    "add_triggers",
                    i,
                    "Choose a new ID or update the existing trigger.",
                ));
            }
            current.push(t.clone());
            changes.added_triggers.push(t.clone());
        }
        Ok(changes)
    }
}

fn problem(field: &str, index: usize, hint: &str) -> Value {
    let mut e = failure("invalid_edit", "Invalid trigger change.", hint);
    e["field"] = field.into();
    e["index"] = index.into();
    e
}

impl Changes {
    pub(super) fn new_file(triggers: &[Trigger]) -> Self {
        Self {
            added_triggers: triggers.to_vec(),
            ..Self::default()
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.added_triggers.is_empty()
            && self.updated_triggers.is_empty()
            && self.removed_triggers.is_empty()
    }

    pub(super) fn review(&self, out: &mut impl Write) -> Result<()> {
        let cols = Size::stdout().map_or(0, |size| usize::from(size.cols));
        for t in &self.removed_triggers {
            describe(out, '-', t, cols)?;
        }
        for Update { before, after } in &self.updated_triggers {
            describe(out, '-', before, cols)?;
            describe(out, '+', after, cols)?;
        }
        for t in &self.added_triggers {
            describe(out, '+', t, cols)?;
        }
        writeln!(
            out,
            "+{} ~{} -{} triggers",
            self.added_triggers.len(),
            self.updated_triggers.len(),
            self.removed_triggers.len()
        )?;
        writeln!(out, "No listener starts.")?;
        Ok(())
    }
}

fn describe(out: &mut impl Write, mark: char, t: &Trigger, cols: usize) -> Result<()> {
    let heading = match t.input() {
        Some(input) => format!("{mark} {} → {input}", t.id()),
        None => format!("{mark} {} · samples", t.id()),
    };
    let detail = match t {
        Trigger::Schedule { cron, .. } => format!("UTC {}", safe_json(cron)?),
        Trigger::Webhook { id, .. } => format!("POST /hooks/{id}"),
    };
    if heading.width() + 1 + detail.width() <= cols {
        writeln!(out, "{heading} {detail}")?;
    } else {
        writeln!(out, "{heading}\n  {detail}")?;
    }
    Ok(())
}
