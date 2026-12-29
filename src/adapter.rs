//! Translate one validated primitive to argv + stdin. Edge values never
//! become executable source, options, file names or environment variables.
use std::{
    collections::BTreeMap,
    io::{BufRead, Cursor, Write},
    path::Path,
    process::Command,
    sync::atomic::AtomicBool,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::value::RawValue;

use crate::model::{DataType, Primitive};
use crate::plan::Step;
use crate::storage::Store;
use crate::value::{self, Transfer, Value};

pub(crate) type Inputs<'a> = BTreeMap<&'a str, Value>;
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
        inputs: &Inputs<'_>,
        store: &Store,
        cancel: &AtomicBool,
        progress: impl FnMut(Stream, &[u8]),
    ) -> Outcome<Value> {
        let task = &step.task;
        outcome(|stderr| {
            let transfer = Transfer::new(store, task, cancel);
            let value = match task {
                Primitive::TextInput { .. } | Primitive::JsonInput { .. } => {
                    Value::from(task.instruction())
                }
                Primitive::FileInput(f) => transfer
                    .read(Path::new(&f.path), f.format)
                    .with_context(|| format!("reading {}", f.path))?,
                Primitive::FileOutput(_) | Primitive::TextOutput(_) | Primitive::JsonOutput(_) => {
                    let value = &inputs["in"];
                    if let Some(path) = task.destination() {
                        transfer.write(Path::new(path), task.overwrite(), value)?;
                    }
                    value.clone()
                }
                _ => {
                    let mut input = bind(step, inputs, store)?;
                    let mut snapshot = task
                        .output()
                        .is_media()
                        .then(|| store.create())
                        .transpose()?;
                    let mut cmd = command(step);
                    self.identify(&mut cmd, "forward");
                    let result = process::stream(
                        &mut cmd,
                        &mut input,
                        snapshot.as_mut().map(|s| s.as_file_mut() as &mut dyn Write),
                        transfer
                            .deadline
                            .saturating_duration_since(std::time::Instant::now()),
                        cancel,
                        progress,
                    );
                    *stderr = result.stderr;
                    let text = result.stdout.map_err(anyhow::Error::msg)?;
                    match snapshot {
                        Some(file) => Value::Media(store.finish(file, task.output())?),
                        None => text.into(),
                    }
                }
            };
            check_output(task, &value)?;
            Ok(value)
        })
    }

    pub fn undo(
        &self,
        task: &Primitive,
        output: &Value,
        store: &Store,
        cancel: &AtomicBool,
        progress: impl FnMut(Stream, &[u8]),
    ) -> Outcome<Value> {
        outcome(|stderr| {
            let mut input = output.reader(store)?;
            let mut cmd = shell(task.compensate().expect("selected compensation hook"));
            self.identify(&mut cmd, "rollback");
            let result = process::stream(
                &mut cmd,
                &mut input,
                None,
                Duration::from_millis(task.timeout_ms()),
                cancel,
                progress,
            );
            *stderr = result.stderr;
            Ok(result.stdout.map_err(anyhow::Error::msg)?.into())
        })
    }
}

fn outcome(f: impl FnOnce(&mut String) -> Result<Value>) -> Outcome<Value> {
    let mut stderr = String::new();
    let stdout = f(&mut stderr).map_err(|e| format!("{e:#}"));
    Outcome { stdout, stderr }
}

/// A reconciled output must satisfy exactly the same contract as a live one.
pub(crate) fn check_output(task: &Primitive, value: &Value) -> Result<()> {
    let text = match value {
        Value::Media(media) => return media.check(task.output()),
        Value::Text(text) => text,
    };
    ensure!(!task.output().is_media(), "expected a media artifact");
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

fn bind<'a>(
    step: &Step,
    inputs: &'a Inputs<'_>,
    store: &'a Store,
) -> Result<Box<dyn BufRead + 'a>> {
    // A shell's raw input never goes through the text or JSON encoder.
    if matches!(step.task, Primitive::Shell(_)) {
        if let Some(template) = &step.template {
            let mut parts = Vec::new();
            let mut text_bytes = 0;
            template.render(step.task.instruction(), |_, name| {
                let value = &inputs[name];
                text_bytes += value.text().map_or(0, str::len);
                ensure!(text_bytes <= MAX_STDIN, "combined stdin exceeds 8 MiB");
                parts.push(value);
                Ok(())
            })?;
            if parts.len() > 1 {
                // Check all the immutable inputs before launching the child.
                for value in inputs.values() {
                    if let Value::Media(media) = value {
                        store.open(media)?;
                    }
                }
            }
            return value::streams(parts, store);
        }
        if inputs.len() == 1 {
            return inputs.first_key_value().unwrap().1.reader(store);
        }
    }
    let fields = inputs
        .iter()
        .map(|(&k, v)| Ok((k, v.text().context("media requires a raw stream")?)))
        .collect::<Result<_>>()?;
    Ok(Box::new(Cursor::new(stdin(step, fields)?)))
}

// Keep JSON values verbatim (including large integers) when they are nested.
#[derive(Serialize)]
#[serde(untagged)]
enum Field<'a> {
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

fn stdin(step: &Step, mut inputs: BTreeMap<&str, &str>) -> Result<Vec<u8>> {
    let task = &step.task;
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
        inputs = unused;
    } else if !shell {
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
            DataType::Text => Field::Text(text),
            DataType::Json => {
                Field::Json(serde_json::from_str(text).context("invalid JSON input")?)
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
