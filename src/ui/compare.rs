//! Compare both sides to the opened graph. An external edit may have
//! come from any writer. A comparison never grants access to the file.
use super::*;
use crate::output::safe_json;
use anyhow::Context as _;
use serde::Serialize;
use std::{collections::BTreeMap, fmt::Write};
use weave::document::{combine::combine, encode, parse};

const MAX_REVIEW: usize = 512 * 1024;

pub(super) struct Changes {
    disk: Document,
    draft: Rc<Vec<u8>>,
    combined: Workflow,
}

impl Changes {
    fn current(&self, editor: &Editor) -> bool {
        !editor.live.running()
            && Rc::ptr_eq(&self.draft, &editor.current)
            && editor.doc.path() == self.disk.path()
            && Document::open(self.disk.path())
                .is_ok_and(|now| now.original_bytes() == self.disk.original_bytes())
    }
}

impl Editor {
    pub(super) fn compare(&mut self) -> Result<()> {
        ensure!(!self.live.running(), "Stop the run first");
        ensure!(self.doc.is_published(), "No base · b c copy");
        let base = parse(self.prior.as_ref().unwrap_or(&self.saved))?;
        let mut disk = match Document::open(self.doc.path()).and_then(|doc| {
            doc.workflow.draft()?;
            Ok(doc)
        }) {
            Ok(doc) => doc,
            Err(_) => {
                self.review(
                    "Cannot compare",
                    "Files → Duplicate\nkeeps your draft.\n\nThe file is missing, unreadable or no longer a Weave draft. Check the file, then use O to compare again.".into(),
                    None,
                );
                return Ok(());
            }
        };
        // Names that already occur in the base use the same layout as
        // reopening. Keep incoming additions unplaced until the local
        // positions are known. Their standalone and final slots can differ.
        let mut incoming = disk.workflow.clone();
        if layout::place_missing(&mut disk.workflow) {
            for (raw, placed) in incoming.nodes.iter_mut().zip(&disk.workflow.nodes) {
                if base.nodes.iter().any(|n| n.id == raw.id) {
                    raw.position = placed.position;
                }
            }
        }
        let changed = self.prior.is_some() || self.doc.original_bytes() != disk.original_bytes();
        let draft = self.graph();
        let other = &incoming;
        let mut body = String::new();
        let candidate = if !self.dirty() {
            writeln!(body, "No draft edits")?;
            None
        } else if !changed {
            writeln!(body, "Disk unchanged · s saves")?;
            None
        } else {
            match placed(&base, draft, other) {
                Ok(next) => Some(next),
                Err(why) => {
                    writeln!(
                        body,
                        "Conflict · keep both\n{}\nFiles → Duplicate",
                        crate::output::label(why.to_string().as_ref())
                    )?;
                    None
                }
            }
        };
        if changed && other == &base {
            writeln!(body, "Same graph · check disk bytes")?;
        }
        summary(&mut body, "Draft", &base, draft)?;
        summary(&mut body, "Disk", &base, other)?;
        writeln!(body, "{}", browser::label(self.doc.path()))?;
        if let Some(next) = &candidate {
            order(&mut body, next, &base, draft, other)?;
        }
        let result = details(&mut body, "Draft", &base, draft)
            .and_then(|()| details(&mut body, "Disk", &base, other));
        if result.is_err() || body.len() > MAX_REVIEW {
            self.review("Compare changes", "Too much to review here. Use Files → Duplicate to keep your draft, then compare the two files.".into(), None);
            return Ok(());
        }
        self.review("Compare changes", body, None);
        if let Mode::Review(panel) = &mut self.mode {
            panel.literal = true;
            panel.combine = candidate.map(|combined| {
                Box::new(Changes {
                    disk,
                    draft: self.current.clone(),
                    combined,
                })
            });
        }
        Ok(())
    }

    pub(super) fn ask_combine(&mut self) -> Result<()> {
        let Mode::Review(panel) = &mut self.mode else {
            return Ok(());
        };
        let Some(changes) = panel.combine.take() else {
            return Ok(());
        };
        let body = std::mem::take(&mut panel.body);
        self.recheck_changes(&changes)?;
        self.review(
            "Combine changes?",
            format!("Draft only · z undo\n{body}"),
            Some(runs::Decision::Combine(changes)),
        );
        if let Mode::Review(panel) = &mut self.mode {
            panel.literal = true;
        }
        Ok(())
    }

    fn recheck_changes(&mut self, changes: &Changes) -> Result<()> {
        if changes.current(self) {
            return Ok(());
        }
        self.review(
            "Compare again",
            "The file or draft changed. Your edits are still here. Back, then O to compare again."
                .into(),
            None,
        );
        anyhow::bail!("Changed · O compare")
    }

    pub(super) fn apply_combine(&mut self, changes: Changes, view: View) -> Result<()> {
        self.recheck_changes(&changes)?;
        let Changes {
            mut disk, combined, ..
        } = changes;
        let saved = Rc::new(encode(&disk.workflow)?);
        let bytes = Rc::new(encode(&combined)?);
        let selected = self
            .selected()
            .ok()
            .and_then(|node| combined.nodes.iter().position(|n| n.id == node.id))
            .unwrap_or(0);
        let mut old = self.snapshot();
        self.swap(
            combined,
            Snapshot {
                bytes,
                selected,
                prior: None,
            },
        )?;

        // From here there is no fallible operation and no disk write. Bind
        // the next save to the exact reviewed bytes. Freeze the old base
        // for every earlier snapshot, including edits made after undo.
        for entry in self.undo.iter_mut().chain(std::iter::once(&mut old)) {
            entry.prior.get_or_insert_with(|| self.saved.clone());
        }
        Self::remember(&mut self.undo, old);
        self.redo.clear();
        disk.workflow = std::mem::take(&mut self.doc.workflow);
        self.doc = disk;
        self.saved = saved;
        self.pick(selected, view);
        self.notice(if self.dirty() {
            "Combined · s to save"
        } else {
            "Matches disk"
        });
        Ok(())
    }
}

fn placed(base: &Workflow, draft: &Workflow, disk: &Workflow) -> Result<Workflow> {
    let mut next = combine(base, draft, disk)?;
    if layout::place_missing(&mut next) {
        encode(&next)?;
    }
    // Never silently move an explicit position or introduce a new pair
    // of superimposed cards. Keep deliberate existing overlaps intact.
    type Bounds = (Position, i32);
    fn boxes(graph: &Workflow) -> BTreeMap<&str, Bounds> {
        graph
            .nodes
            .iter()
            .filter_map(|n| {
                Some((
                    n.id.as_str(),
                    (n.position?, i32::from(card_height(graph, n))),
                ))
            })
            .collect()
    }
    fn overlap((p, a): Bounds, (q, b): Bounds) -> bool {
        p.x.abs_diff(q.x) < u32::from(CARD_WIDTH) && p.y < q.y + b && q.y < p.y + a
    }
    let original = [boxes(draft), boxes(disk)];
    let cards: Vec<_> = boxes(&next).into_iter().collect();
    for (i, &(a, rect)) in cards.iter().enumerate() {
        for &(b, other) in &cards[..i] {
            ensure!(
                !overlap(rect, other)
                    || original.iter().any(|positions| {
                        positions
                            .get(a)
                            .zip(positions.get(b))
                            .is_some_and(|(&x, &y)| overlap(x, y))
                    }),
                "Move a card first · {a} overlaps {b}"
            );
        }
    }
    Ok(next)
}

fn summary(out: &mut String, side: &str, old: &Workflow, new: &Workflow) -> Result<()> {
    let mut parts = Vec::new();
    fn count<T: Eq>(parts: &mut Vec<String>, name: &str, a: &[T], b: &[T]) {
        if a == b {
            return;
        }
        if a.starts_with(b) || b.starts_with(a) {
            let delta = b.len() as isize - a.len() as isize;
            let plural = if delta.abs() == 1 { "" } else { "s" };
            parts.push(format!("{delta:+} {name}{plural}"));
        } else {
            parts.push(format!("{name} edits"));
        }
    }
    if old.on_failure != new.on_failure {
        parts.push(safe_json(&new.on_failure)?);
    }
    count(&mut parts, "trigger", &old.triggers, &new.triggers);
    count(&mut parts, "card", &old.nodes, &new.nodes);
    count(&mut parts, "wire", &old.edges, &new.edges);
    count(&mut parts, "loop", &old.loops, &new.loops);
    if old.definitions != new.definitions {
        parts.push("definitions".into());
    }
    if old.schema != new.schema {
        parts.push("schema".into());
    }
    if !parts.is_empty() {
        writeln!(out, "{side} {}", parts.join("\n     "))?;
    }
    Ok(())
}

fn order(
    out: &mut String,
    next: &Workflow,
    base: &Workflow,
    draft: &Workflow,
    disk: &Workflow,
) -> Result<()> {
    if (draft.nodes != base.nodes && disk.nodes != base.nodes && draft.nodes != disk.nodes)
        || disk.nodes.iter().any(|n| n.position.is_none())
    {
        writeln!(out, "\nCombined cards")?;
        for (i, node) in next.nodes.iter().enumerate() {
            let p = node.position.context("Cannot place card")?;
            writeln!(out, "#{} {} ({}, {})", i + 1, node.id, p.x, p.y)?;
        }
    }
    if draft.triggers != base.triggers
        && disk.triggers != base.triggers
        && draft.triggers != disk.triggers
    {
        writeln!(out, "\nCombined triggers")?;
        for (i, trigger) in next.triggers.iter().enumerate() {
            writeln!(out, "#{} {}", i + 1, trigger.id())?;
        }
    }
    Ok(())
}

fn details(out: &mut String, side: &str, old: &Workflow, new: &Workflow) -> Result<()> {
    writeln!(out, "\n{side}")?;
    if old == new {
        writeln!(out, "Unchanged")?;
        return Ok(());
    }
    field(out, "Failure policy", &old.on_failure, &new.on_failure)?;
    entries(out, "Trigger", &old.triggers, &new.triggers, |t| t.id())?;
    entries(out, "Card", &old.nodes, &new.nodes, |n| &n.id)?;
    entries(out, "Wire", &old.edges, &new.edges, |e| &e.to)?;
    field(out, "Loops", &old.loops, &new.loops)?;
    field(out, "Definitions", &old.definitions, &new.definitions)?;
    field(out, "Schema", &old.schema, &new.schema)
}

fn field<T: Eq + Serialize>(out: &mut String, name: &str, old: &T, new: &T) -> Result<()> {
    if old != new {
        writeln!(out, "{name}\n- {}\n+ {}", safe_json(old)?, safe_json(new)?)?;
    }
    ensure!(out.len() <= MAX_REVIEW, "review too large");
    Ok(())
}

fn entries<T: Eq + Serialize>(
    out: &mut String,
    name: &str,
    old: &[T],
    new: &[T],
    key: impl Fn(&T) -> &str,
) -> Result<()> {
    if old == new {
        return Ok(());
    }
    let mut before: BTreeMap<_, _> = old
        .iter()
        .enumerate()
        .map(|(i, value)| (key(value), (i + 1, value)))
        .collect();
    for (i, value) in new.iter().enumerate() {
        let id = key(value);
        let ordinal = i + 1;
        if let Some((previous, initial)) = before.remove(id) {
            if previous != ordinal {
                writeln!(out, "{name} {id} #{previous} → #{ordinal}")?;
            }
            field(out, &format!("{name} {id}"), initial, value)?;
        } else {
            writeln!(out, "+ {name} #{ordinal} {id}\n{}", safe_json(value)?)?;
        }
        ensure!(out.len() <= MAX_REVIEW, "review too large");
    }
    for (id, (ordinal, value)) in before {
        writeln!(out, "- {name} #{ordinal} {id}\n{}", safe_json(value)?)?;
        ensure!(out.len() <= MAX_REVIEW, "review too large");
    }
    Ok(())
}
