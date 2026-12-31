//! Three-way comparison of editor drafts. Never infers a rename from
//! content or treats an array index alone as card or binding identity.
use crate::{model::Workflow, trigger::Trigger};
use anyhow::{Result, ensure};
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

/// Inputs use the same layout convention as the editor. Keep explicit
/// positions, including those in the newly opened document. Never write.
pub fn combine(base: &Workflow, draft: &Workflow, disk: &Workflow) -> Result<Workflow> {
    let combined = Workflow {
        version: choose(&base.version, &draft.version, &disk.version, "version")?,
        schema: choose(&base.schema, &draft.schema, &disk.schema, "schema")?,
        on_failure: choose(
            &base.on_failure,
            &draft.on_failure,
            &disk.on_failure,
            "failure policy",
        )?,
        nodes: entries(&base.nodes, &draft.nodes, &disk.nodes, "card", |n| &n.id)?,
        edges: entries(&base.edges, &draft.edges, &disk.edges, "input", |e| &e.to)?,
        loops: choose(&base.loops, &draft.loops, &disk.loops, "loops")?,
        triggers: entries(
            &base.triggers,
            &draft.triggers,
            &disk.triggers,
            "trigger",
            Trigger::id,
        )?,
        definitions: choose(
            &base.definitions,
            &draft.definitions,
            &disk.definitions,
            "definitions",
        )?,
    };
    // Independent edits can still create a cycle, break typed bindings,
    // invalidate a trigger, or together exceed a document limit.
    combined.draft()?;
    super::encode(&combined)?;
    Ok(combined)
}

fn choose<T: Eq + Clone>(base: &T, draft: &T, disk: &T, label: &str) -> Result<T> {
    if draft == base || draft == disk {
        return Ok(disk.clone());
    }
    ensure!(disk == base, "Both changed {label}");
    Ok(draft.clone())
}

fn entries<T: Eq + Clone>(
    base: &[T],
    draft: &[T],
    disk: &[T],
    label: &str,
    key: impl Fn(&T) -> &str,
) -> Result<Vec<T>> {
    if draft == base || draft == disk {
        return Ok(disk.to_owned());
    }
    if disk == base {
        return Ok(draft.to_owned());
    }
    // Both sides changed this list. Only align the original sequence
    // when every stable key is still present in the same order.
    let retains = |side: &[T]| {
        side.len() >= base.len() && base.iter().zip(side).all(|(a, b)| key(a) == key(b))
    };
    ensure!(
        retains(draft) && retains(disk),
        "Check {label} order or removals"
    );
    let mut result = Vec::new();
    for (i, old) in base.iter().enumerate() {
        let name = format!("{label} {}", key(old));
        result.push(choose(old, &draft[i], &disk[i], &name)?);
    }
    // Keep disk order, then append genuinely local additions. A shared
    // input or ID may appear once only, with identical content.
    let mut added = BTreeMap::new();
    for entry in disk[base.len()..].iter().chain(&draft[base.len()..]) {
        if let Some(other) = added.insert(key(entry), entry) {
            ensure!(entry == other, "Both added {label} {}", key(entry));
        } else {
            result.push(entry.clone());
        }
    }
    Ok(result)
}
