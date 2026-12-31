//! Inspect the bindings of an expanded forward step against one report.
//! This is deliberately separate from the redacted MCP view. Neither can
//! prove what bytes an external process read or reconstruct an older attempt.
use super::{Binding, Run, Source, Value};
use crate::{model::DataType, recovery::Saved};
use serde::Serialize;
use std::{collections::BTreeMap, sync::Arc};

#[derive(Debug, Serialize)]
pub struct StepInputs {
    pub step: Arc<str>,
    pub status: &'static str,
    pub attempt: u64,
    /// Includes control dependencies such as the other members of a
    /// counted region, even when every named port is already settled.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<Arc<str>>,
    pub inputs: BTreeMap<String, BoundInput>,
    pub gates: Vec<BoundInput>,
}

/// Keep exact JSON as UTF-8, including whitespace and number spellings.
/// Media contributes metadata only. Gates never deliver data.
#[derive(Debug, Serialize)]
pub struct BoundInput {
    pub status: &'static str,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub format: Option<DataType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<Arc<str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_status: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_attempt: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Arc<str>>,
}

impl BoundInput {
    pub fn origin(&self) -> String {
        match (&self.source, &self.output) {
            (Some(id), Some(output)) => format!("{id}.{output}"),
            (Some(id), None) => id.to_string(),
            _ => "initial".into(),
        }
    }
}

impl Saved {
    /// Use the scheduler's resolver on the saved plan, including round
    /// selection, decision arms and package gates. Share all retained text.
    pub fn step_inputs(&self) -> impl Iterator<Item = StepInputs> + '_ {
        let ids: Vec<Arc<str>> = self
            .plan
            .steps
            .iter()
            .map(|s| Arc::from(s.id.as_str()))
            .collect();
        let record = |i: usize| &self.report.nodes[&self.plan.steps[i].id];
        self.plan.steps.iter().enumerate().map(move |(i, step)| {
            let bind = |binding: &Binding, format| {
                let candidates = binding.candidates();
                let (status, index, value) = match Run::resolved(&self.plan, binding, record) {
                    Source::Initial(v) => ("initial", None, Some(Value::from(v))),
                    Source::Active(j) => ("available", Some(j), record(j).state.value().cloned()),
                    Source::Waiting { index, .. } => ("waiting", Some(index), None),
                    Source::Failed(j) => (record(j).state.label(), Some(j), None),
                    Source::Inactive => {
                        // A skipped loop suffix must not obscure its last real decision.
                        let cause = candidates
                            .iter()
                            .rev()
                            .find(|c| record(c.index).decision.is_some())
                            .unwrap_or(&candidates[0]);
                        ("inactive", Some(cause.index), None)
                    }
                };
                let (bytes, value) = match (format, value) {
                    (Some(_), Some(Value::Text(v))) => (Some(v.len() as u64), Some(v)),
                    (Some(_), Some(Value::Media(m))) => (Some(m.bytes), None),
                    _ => (None, None),
                };
                BoundInput {
                    status,
                    format,
                    bytes,
                    value,
                    source: index.map(|j| ids[j].clone()),
                    output: index.and_then(|j| {
                        candidates
                            .iter()
                            .find(|c| c.index == j)
                            .and_then(|c| c.port(&self.plan))
                            .map(str::to_owned)
                    }),
                    source_status: index.map(|j| record(j).state.label()),
                    source_attempt: index.map(|j| record(j).attempt),
                }
            };
            StepInputs {
                step: ids[i].clone(),
                status: record(i).state.label(),
                attempt: record(i).attempt,
                blocked_by: if matches!(record(i).state, super::State::Blocked { .. }) {
                    self.report
                        .blocked_by(&self.plan, step)
                        .map(|j| ids[j].clone())
                        .collect()
                } else {
                    Vec::new()
                },
                inputs: step
                    .inputs
                    .iter()
                    .map(|(port, binding)| {
                        (port.clone(), bind(binding, Some(step.task.inputs()[port])))
                    })
                    .collect(),
                gates: step
                    .gates
                    .iter()
                    .map(|binding| bind(binding, None))
                    .collect(),
            }
        })
    }
}
