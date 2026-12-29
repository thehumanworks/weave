//! Template syntax is checked when compiling a graph. The only generated shell
//! text is a fixed command followed by the user's own redirect or pipeline.
use std::ops::Range;

use anyhow::{Context, Result, ensure};

use crate::model::Primitive;

const OPEN: &str = "{{";
const END: &str = ".out}}";

// Preserve tokens stored as literal text when only surrounding prose or
// command arguments changed. Choosing Vars always expresses intent.
pub(crate) fn enabled_on_edit(task: &Primitive, value: &str, inserted: bool) -> bool {
    fn markers(text: &str) -> impl Iterator<Item = &str> {
        text.split(OPEN).skip(1).filter_map(|token| {
            let key = token
                .split_once("}}")
                .map_or(token.trim_end_matches('}'), |(key, _)| key);
            key.strip_suffix(".out")
        })
    }
    // A damaged stream selector must fail validation. Otherwise a typo
    // such as "{{src.out} > dest" would run as a literal redirect and could
    // truncate dest even though the command itself failed.
    if matches!(task, Primitive::Shell(_)) && (task.is_template() || inserted) {
        let start = value.trim_start();
        if start.starts_with(OPEN)
            || start
                .split_whitespace()
                .next()
                .is_some_and(|t| t.contains(END))
        {
            return true;
        }
    }
    if markers(value).next().is_none() {
        return false;
    }
    if inserted || task.is_template() || markers(value).ne(markers(task.instruction())) {
        return true;
    }
    // Adding a pipe or redirect to a bare starter makes it a stream selector.
    matches!(task, Primitive::Shell(_))
        && task.instruction().trim().starts_with(OPEN)
        && task.instruction().trim().ends_with(END)
        && value
            .trim_start()
            .strip_prefix(task.instruction().trim())
            .is_some_and(|tail| tail.trim_start().starts_with(['>', '|']))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Template {
    /// Ranges of port names in the original instruction. No copy per reference.
    names: Vec<Range<usize>>,
    pub command: Option<String>,
}

impl Template {
    pub fn compile(task: &Primitive) -> Result<Option<Self>> {
        if !task.is_template() {
            return Ok(None);
        }
        let text = task.instruction();
        let shell = matches!(task, Primitive::Shell(_));
        let mut names = Vec::new();
        let mut left = text;
        while let Some((before, token)) = left.split_once(OPEN) {
            ensure!(
                !shell || before.trim().is_empty(),
                "Start with {{{{port.out}}}}, then redirect (>) or pipe (|)"
            );
            let (key, rest) = token.split_once("}}").context("Unclosed input reference")?;
            let name = key
                .strip_suffix(".out")
                .context("Use {{port.out}} for a wired input")?;
            ensure!(
                task.inputs().contains_key(name),
                "Unknown input {name:?}. Use the receiving port name"
            );
            let start = text.len() - token.len();
            names.push(start..start + name.len());
            left = rest;
        }
        ensure!(
            !names.is_empty(),
            "Template needs a {{{{port.out}}}} reference"
        );
        let command = if shell {
            let tail = left.trim_start();
            let rest = tail
                .strip_prefix(">>")
                .or_else(|| tail.strip_prefix(['>', '|']));
            ensure!(
                tail.is_empty()
                    || rest.is_some_and(|s| !s.trim_start().is_empty()
                        && !s.trim_start().starts_with(['|', '>', '&'])),
                "Follow the input with > file, >> file or | command"
            );
            Some(format!("cat {tail}"))
        } else {
            None
        };
        Ok(Some(Self { names, command }))
    }

    /// A shell gets just the streams in reference order. An agent gets the
    /// literal surrounding prompt as well. Never parse the result of a lookup.
    pub fn render<'a>(
        &self,
        text: &'a str,
        mut write: impl FnMut(&'a str, &'a str) -> Result<()>,
    ) -> Result<&'a str> {
        let mut cursor = 0;
        for range in &self.names {
            let literal = if self.command.is_some() {
                ""
            } else {
                &text[cursor..range.start - OPEN.len()]
            };
            write(literal, &text[range.clone()])?;
            cursor = range.end + END.len();
        }
        Ok(if self.command.is_some() {
            ""
        } else {
            &text[cursor..]
        })
    }
}
