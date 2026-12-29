//! Translate one validated primitive to argv + stdin. Edge values never
//! become executable source, options, file names or environment variables.
use std::{collections::BTreeMap, process::Command, sync::atomic::AtomicBool, time::Duration};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::value::RawValue;

use crate::model::{DataType, Primitive};
use crate::process::{self, Outcome, Stream};

fn shell(source: &str) -> Command {
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", "--", source, "weave"]);
    cmd
}

fn command(task: &Primitive) -> Command {
    let (agent, args): (_, &[&str]) = match task {
        Primitive::Shell(s) => return shell(&s.command),
        Primitive::Claude(a) => (
            a,
            &[
                "--print",
                "--safe-mode",
                "--restricted",
                "--strict-mcp-config",
                "--permission-prompts",
                "none",
                "--tools",
                "",
                "--no-session-persistence",
                "--output-format",
                "text",
            ],
        ),
        Primitive::Codex(a) => (
            a,
            &[
                "exec",
                "--sandbox",
                "read-only",
                "--ephemeral",
                "--color",
                "never",
                "--skip-git-repo-check",
                "--no-read-memories",
                "--no-subagents",
                "--web-search",
                "disabled",
            ],
        ),
        Primitive::Pi(a) => (
            a,
            &[
                "--print",
                "--no-session",
                "--no-tools",
                "--no-extensions",
                "--no-mcp",
                "--no-skills",
                "--no-prompt-templates",
                "--no-context-files",
                "--no-approve",
                "--offline",
            ],
        ),
    };
    let mut cmd = Command::new(task.kind());
    cmd.args(args);
    if let Some(name) = &agent.model {
        cmd.args(["--model", name]);
    }
    if matches!(task, Primitive::Codex(_)) {
        cmd.arg("-");
    }
    cmd
}

/// Stable effect identity is independent of attempt number. Nested ephemeral
/// runs must not accidentally inherit the identity of a parent Weave command.
#[derive(Clone, Copy)]
pub(crate) struct Invocation<'a> {
    pub run_id: Option<&'a str>,
    pub step: &'a str,
    pub attempt: u64,
}

impl Invocation<'_> {
    fn identify(&self, cmd: &mut Command, phase: &str) {
        cmd.env("WEAVE_STEP_ID", self.step)
            .env("WEAVE_PHASE", phase)
            .env("WEAVE_ATTEMPT", self.attempt.to_string());
        if let Some(id) = self.run_id {
            cmd.env("WEAVE_RUN_ID", id)
                .env("WEAVE_EFFECT_ID", format!("{id}/{}/{phase}", self.step));
        } else {
            cmd.env_remove("WEAVE_RUN_ID").env_remove("WEAVE_EFFECT_ID");
        }
    }

    pub fn execute(
        &self,
        task: &Primitive,
        input: &[u8],
        cancel: &AtomicBool,
        progress: impl FnMut(Stream, &[u8]),
    ) -> Outcome {
        let mut cmd = command(task);
        self.identify(&mut cmd, "forward");
        let timeout = Duration::from_millis(task.timeout_ms());
        let mut outcome = process::run(&mut cmd, input, timeout, cancel, progress);
        outcome.stdout = outcome.stdout.and_then(|text| {
            check_output(task, &text).map_err(|e| e.to_string())?;
            Ok(text)
        });
        outcome
    }

    pub fn undo(
        &self,
        task: &Primitive,
        output: &str,
        cancel: &AtomicBool,
        progress: impl FnMut(Stream, &[u8]),
    ) -> Outcome {
        let mut cmd = shell(task.compensate().expect("selected compensation hook"));
        self.identify(&mut cmd, "rollback");
        process::run(
            &mut cmd,
            output.as_bytes(),
            Duration::from_millis(task.timeout_ms()),
            cancel,
            progress,
        )
    }
}

/// A reconciled output must satisfy exactly the same contract as a live one.
pub(crate) fn check_output(task: &Primitive, text: &str) -> Result<()> {
    ensure!(text.len() <= process::STDOUT_LIMIT, "stdout exceeds 1 MiB");
    if task.output() == DataType::Json {
        serde_json::from_str::<&RawValue>(text)
            .map_err(|e| anyhow::anyhow!("expected JSON on stdout: {e}"))?;
    } else if !matches!(task, Primitive::Shell(_)) {
        ensure!(
            !text.trim().is_empty(),
            "{} returned an empty response",
            task.kind()
        );
    }
    Ok(())
}

// Keep JSON values verbatim (including large integers) when they are nested.
#[derive(Serialize)]
#[serde(untagged)]
enum Value<'a> {
    Text(&'a str),
    Json(&'a RawValue),
}

pub(crate) fn stdin(task: &Primitive, inputs: BTreeMap<&str, &str>) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if matches!(task, Primitive::Shell(_)) {
        if inputs.len() <= 1 {
            return Ok(inputs
                .values()
                .next()
                .copied()
                .unwrap_or("")
                .as_bytes()
                .to_owned());
        }
    } else {
        bytes.extend_from_slice(task.instruction().as_bytes());
        if inputs.is_empty() {
            return Ok(bytes);
        }
        bytes.extend_from_slice(b"\n\nInputs (JSON):\n");
    }

    // Use one object in stable port order, regardless of completion order.
    // Stream fields into a capped buffer to avoid multiplying fan-in by output size.
    bytes.push(b'{');
    for (n, (key, text)) in inputs.into_iter().enumerate() {
        if n > 0 {
            bytes.push(b',');
        }
        serde_json::to_writer(&mut bytes, key)?;
        bytes.push(b':');
        let value = match task.inputs()[key] {
            DataType::Text => Value::Text(text),
            DataType::Json => {
                Value::Json(serde_json::from_str(text).context("invalid JSON input")?)
            }
        };
        serde_json::to_writer(&mut bytes, &value)?;
        ensure!(
            bytes.len() < 8 * 1024 * 1024,
            "combined stdin exceeds 8 MiB"
        );
    }
    bytes.push(b'}');
    Ok(bytes)
}
