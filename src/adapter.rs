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
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use tempfile::NamedTempFile;

use crate::model::{DataType, Primitive, ServiceTier};
use crate::plan::Step;
use crate::process::{self, Outcome, Stream};
use crate::storage::Store;
use crate::value::{self, Transfer, Value};
use crate::{document, structured};

pub(crate) type Inputs<'a> = BTreeMap<&'a str, Value>;

fn shell(source: &str) -> Command {
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", "--", source, "weave"]);
    cmd
}

fn command(step: &Step) -> Result<(Command, Option<NamedTempFile>)> {
    let task = &step.task;
    let (agent, args): (_, &[&str]) = match task {
        Primitive::Shell(s) => {
            return Ok((
                shell(
                    step.template
                        .as_ref()
                        .and_then(|t| t.command.as_deref())
                        .unwrap_or(&s.command),
                ),
                None,
            ));
        }
        // Leave permissions and tool selection to each CLI's own configuration.
        Primitive::Claude(a) => (a, &["--print", "--no-session-persistence"]),
        Primitive::Codex(a) => (
            a,
            &[
                "exec",
                "--ephemeral",
                "--color",
                "never",
                "--skip-git-repo-check",
            ],
        ),
        Primitive::Pi(a) => (a, &["--print", "--no-session"]),
        _ => unreachable!("native nodes never launch subprocesses"),
    };
    let mut cmd = Command::new(task.kind());
    cmd.args(args);
    let mut schema_file = None;
    match task {
        Primitive::Claude(_) => {
            cmd.arg("--output-format");
            if let Some(example) = &agent.output_example {
                cmd.args(["json", "--json-schema"])
                    .arg(structured::schema(example)?);
            } else {
                cmd.arg("text");
            }
        }
        Primitive::Codex(_) => {
            if let Some(example) = &agent.output_example {
                let mut file = NamedTempFile::new().context("creating Codex schema file")?;
                file.write_all(structured::schema(example)?.as_bytes())
                    .context("writing Codex schema")?;
                cmd.arg("--output-schema").arg(file.path());
                schema_file = Some(file);
            }
        }
        _ => {}
    }
    if let Some(name) = &agent.model {
        cmd.args(["--model", name]);
    }
    if let Some(level) = task.effort() {
        match task {
            Primitive::Claude(_) => cmd.args(["--effort", level]),
            Primitive::Pi(_) => cmd.args(["--thinking", level]),
            Primitive::Codex(_) => cmd
                .arg("-c")
                .arg(format!("model_reasoning_effort=\"{level}\"")),
            _ => unreachable!("only agents have reasoning effort"),
        };
    }
    if let Primitive::Codex(agent) = task {
        if let Some(tier) = agent.service_tier {
            let value = match tier {
                ServiceTier::Standard => "standard",
                ServiceTier::Fast => "fast",
            };
            cmd.args(["--service-tier", value]);
        }
        cmd.arg("-");
    }
    Ok((cmd, schema_file))
}

// Capture privately to keep the envelope and provider diagnostics out of
// progress events, journal stderr and nonzero-exit stdout excerpts.
#[derive(Default)]
struct Response(Vec<u8>);

impl Write for Response {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.0.len() + bytes.len() > process::STDOUT_LIMIT {
            return Err(std::io::Error::other("stdout exceeds 1 MiB"));
        }
        self.0.write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Response {
    fn output(self, task: &Primitive) -> Result<Value> {
        let text = String::from_utf8(self.0).context("invalid UTF-8 on stdout")?;
        if !matches!(task, Primitive::Claude(_)) {
            return Ok(text.into());
        }
        #[derive(Deserialize)]
        struct Envelope<'a> {
            r#type: String,
            subtype: String,
            is_error: bool,
            #[serde(borrow)]
            structured_output: &'a RawValue,
        }
        let failure = "expected a successful Claude result with structured_output";
        ensure!(
            text.trim_start().starts_with('{') && document::check_json(&text).is_ok(),
            "{failure}"
        );
        let envelope: Envelope =
            serde_json::from_str(&text).map_err(|_| anyhow::anyhow!(failure))?;
        ensure!(
            envelope.r#type == "result" && envelope.subtype == "success" && !envelope.is_error,
            "{failure}"
        );
        Ok(envelope.structured_output.get().into())
    }
}

/// Stable effect identity is independent of attempt number. Nested ephemeral
/// runs must not accidentally inherit the identity of a parent Weave command.
#[derive(Clone, Copy)]
pub(crate) struct Invocation<'a> {
    pub run_id: Option<&'a str>,
    pub step: &'a str,
    pub attempt: u64,
}

/// Pure control nodes produce a single verifiable value from committed inputs.
/// Resolution of an interrupted worker must apply the same rule.
pub(crate) fn control_value(task: &Primitive, inputs: &Inputs<'_>) -> Result<Value> {
    match task {
        Primitive::Loop { .. } => {
            ensure!(inputs.len() == 1, "loop needs one active input");
            Ok(inputs.first_key_value().unwrap().1.clone())
        }
        Primitive::Join { .. } => {
            ensure!(!inputs.is_empty(), "join needs an active input");
            let mut bytes = Vec::new();
            encode_fields(&mut bytes, task, text_fields(inputs)?)?;
            Ok(String::from_utf8(bytes)?.into())
        }
        _ => unreachable!("only Loop and Join have computed control values"),
    }
}

impl Invocation<'_> {
    fn identify(&self, cmd: &mut Command, phase: &str) {
        cmd.env_remove("OPENAI_API_KEY")
            .env("WEAVE_STEP_ID", self.step)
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
        mut progress: impl FnMut(Stream, &[u8]),
    ) -> Outcome<Value> {
        let task = &step.task;
        outcome(|stderr| {
            let transfer = Transfer::new(store, task, cancel);
            let value = match task {
                Primitive::TextInput { .. } | Primitive::JsonInput { .. } => {
                    Value::from(task.instruction())
                }
                Primitive::Decision(_) => unreachable!("engine evaluates decisions"),
                Primitive::Loop { .. } | Primitive::Join { .. } => control_value(task, inputs)?,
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
                    let (mut cmd, _schema_file) = command(step)?;
                    let structured = task.agent().is_some_and(|a| a.output_example.is_some());
                    let mut response = Response::default();
                    let sink = if structured {
                        Some(&mut response as &mut dyn Write)
                    } else {
                        snapshot.as_mut().map(|s| s as &mut dyn Write)
                    };
                    self.identify(&mut cmd, "forward");
                    let result = process::stream(
                        &mut cmd,
                        &mut input,
                        sink,
                        transfer
                            .deadline
                            .map(|end| end.saturating_duration_since(std::time::Instant::now())),
                        cancel,
                        |stream, bytes| {
                            if !structured {
                                progress(stream, bytes);
                            }
                        },
                    );
                    if structured {
                        result.stdout.map_err(anyhow::Error::msg)?;
                        response.output(task)?
                    } else {
                        *stderr = result.stderr;
                        let text = result.stdout.map_err(anyhow::Error::msg)?;
                        match snapshot {
                            Some(file) => Value::Media(store.finish(file, task.output())?),
                            None => text.into(),
                        }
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
                task.timeout_ms().map(Duration::from_millis),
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
    if let Some(example) = task.agent().and_then(|a| a.output_example.as_ref()) {
        structured::check_output(example, text)?;
    } else if task.output() == DataType::Json {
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
    Ok(Box::new(Cursor::new(stdin(step, text_fields(inputs)?)?)))
}

fn text_fields<'a>(inputs: &'a Inputs<'_>) -> Result<BTreeMap<&'a str, &'a str>> {
    inputs
        .iter()
        .map(|(&k, v)| Ok((k, v.text().context("media requires a raw stream")?)))
        .collect()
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
    if !inputs.is_empty() {
        if !shell {
            append(&mut bytes, "\n\nInputs (JSON):\n")?;
        }
        encode_fields(&mut bytes, task, inputs)?;
    }
    if let Primitive::Pi(agent) = task
        && let Some(example) = &agent.output_example
    {
        append(
            &mut bytes,
            "\n\nReturn only one JSON object matching this JSON Schema. No Markdown or commentary.\n",
        )?;
        append(&mut bytes, &structured::schema(example)?)?;
    }
    Ok(bytes)
}

fn encode_fields(
    mut bytes: &mut Vec<u8>,
    task: &Primitive,
    inputs: BTreeMap<&str, &str>,
) -> Result<()> {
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Agent, Ports};
    use crate::template::Template;

    #[test]
    fn effort_is_validated_and_never_overrides_the_default_unless_set() {
        for (kind, flag, value) in [
            ("pi", "--thinking", "high"),
            ("claude", "--effort", "high"),
            ("codex", "-c", "model_reasoning_effort=\"high\""),
        ] {
            let plan = |level: Option<&str>| {
                let mut task = serde_json::json!({"kind":kind,"prompt":"Review."});
                if let Some(level) = level {
                    task["effort"] = level.into();
                }
                let graph: crate::model::Workflow = serde_json::from_value(serde_json::json!({
                    "version":1,"nodes":[{"id":"ask","task":task}],"edges":[]
                }))
                .unwrap();
                graph.validate()
            };
            assert!(plan(Some("--not-an-option")).is_err());
            for level in [None, Some("default"), Some("high")] {
                let plan = plan(level).unwrap();
                let step = &plan.steps[0];
                assert_eq!(step.task.timeout_ms(), None);
                let (cmd, _) = command(step).unwrap();
                let args: Vec<_> = cmd.get_args().map(|arg| arg.to_str().unwrap()).collect();
                if level == Some("high") {
                    assert!(
                        args.windows(2).any(|pair| pair == [flag, value]),
                        "{args:?}"
                    );
                } else {
                    assert!(!args.contains(&flag));
                }
                if kind == "codex" {
                    assert_eq!(args.last(), Some(&"-"));
                }
            }
        }
    }

    #[test]
    fn prompt_templates_bind_once_preserve_json_and_limit_the_complete_message() {
        let task = Primitive::Pi(Agent {
            output_example: None,
            prompt: "{{a.out}}\n{{a.out}}.".to_string(),
            inputs: Ports::from([("a".into(), DataType::Text), ("b".into(), DataType::Json)]),
            model: None,
            effort: None,
            service_tier: None,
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
            gates: Vec::new(),
            max_steps: None,
            last_feedback: None,
            repeat: None,
            may_skip: false,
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
