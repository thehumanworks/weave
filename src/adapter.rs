//! Translate one validated primitive to argv + stdin. Edge values never
//! become executable source, options, file names or environment variables.
use std::{collections::BTreeMap, process::Command, sync::atomic::AtomicBool, time::Duration};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::value::RawValue;

use crate::model::{DataType, Primitive};
use crate::plan::Step;
use crate::process::{self, Outcome, Stream};

fn shell(source: &str) -> Command {
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", "--", source, "weave"]);
    cmd
}

fn command(step: &Step) -> Command {
    let task = &step.task;
    let (agent, args): (_, &[&str]) = match task {
        Primitive::Shell(s) => {
            return shell(
                step.template
                    .as_ref()
                    .and_then(|t| t.command.as_deref())
                    .unwrap_or(&s.command),
            );
        }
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
        _ => unreachable!("native nodes never launch subprocesses"),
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
        step: &Step,
        input: &[u8],
        cancel: &AtomicBool,
        progress: impl FnMut(Stream, &[u8]),
    ) -> Outcome {
        let task = &step.task;
        if !task.is_process() {
            let text = if task.is_writer() {
                String::from_utf8(input.to_vec()).map_err(|e| e.to_string())
            } else {
                Ok(task.instruction().to_owned())
            };
            return Outcome {
                stdout: text,
                stderr: String::new(),
            };
        }
        let mut cmd = command(step);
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
    } else if task.is_process() && !matches!(task, Primitive::Shell(_)) {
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

const MAX_STDIN: usize = 8 * 1024 * 1024;

fn append(bytes: &mut Vec<u8>, value: &str) -> Result<()> {
    ensure!(
        bytes.len() + value.len() <= MAX_STDIN,
        "combined stdin exceeds 8 MiB"
    );
    bytes.extend_from_slice(value.as_bytes());
    Ok(())
}

pub(crate) fn stdin(step: &Step, mut inputs: BTreeMap<&str, &str>) -> Result<Vec<u8>> {
    let task = &step.task;
    if !task.is_process() {
        return Ok(inputs
            .get("in")
            .map_or_else(Vec::new, |s| s.as_bytes().to_vec()));
    }
    let mut bytes = Vec::new();
    let shell = matches!(task, Primitive::Shell(_));
    if let Some(template) = &step.template {
        let mut unused = inputs.clone();
        let tail = template.render(task.instruction(), |literal, name| {
            append(&mut bytes, literal)?;
            unused.remove(name);
            append(&mut bytes, inputs[name])
        })?;
        append(&mut bytes, tail)?;
        if shell {
            return Ok(bytes);
        }
        inputs = unused;
    } else if shell {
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
        append(&mut bytes, task.instruction())?;
    }
    if inputs.is_empty() {
        return Ok(bytes);
    }
    if !shell {
        append(&mut bytes, "\n\nInputs (JSON):\n")?;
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
            _ => anyhow::bail!("media requires a raw stream"),
        };
        serde_json::to_writer(&mut bytes, &value)?;
        ensure!(bytes.len() < MAX_STDIN, "combined stdin exceeds 8 MiB");
    }
    bytes.push(b'}');
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Agent, Ports};
    use crate::template::Template;

    #[test]
    fn prompt_templates_bind_once_preserve_json_and_limit_the_complete_message() {
        let task = Primitive::Pi(Agent {
            prompt: "{{a.out}}\n{{a.out}}.".to_string(),
            inputs: Ports::from([("a".into(), DataType::Text), ("b".into(), DataType::Json)]),
            model: None,
            timeout_ms: None,
            compensate: None,
            template: true,
        });
        let step = Step {
            id: "ask".into(),
            template: Template::compile(&task).unwrap(),
            task,
            inputs: BTreeMap::new(),
            dependencies: Default::default(),
        };
        let repeated = "{{b.out}}\n";
        let bind = |data| {
            stdin(
                &step,
                BTreeMap::from([("a", data), ("b", "123456789012345678901")]),
            )
        };
        let result = bind(repeated).unwrap();
        assert_eq!(
            result,
            b"{{b.out}}\n\n{{b.out}}\n.\n\nInputs (JSON):\n{\"b\":123456789012345678901}"
        );
        let long = "x".repeat(MAX_STDIN / 2);
        assert!(bind(&long).unwrap_err().to_string().contains("8 MiB"));
    }
}
