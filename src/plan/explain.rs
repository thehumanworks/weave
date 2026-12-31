//! Describe the compiled occurrences rather than reconstructing them from
//! canvas edges. Omit instruction text, path names, literal values and logs.
use super::{Binding, Decision, Plan, Primitive, RepeatRole, Step};
use serde_json::{Value, json};

impl Plan {
    /// Number of expanded steps that can perform each kind of effect.
    pub fn effects(&self) -> std::collections::BTreeMap<&'static str, usize> {
        let mut counts = std::collections::BTreeMap::new();
        for effect in self.steps.iter().flat_map(Step::effects) {
            *counts.entry(effect).or_default() += 1;
        }
        counts
    }

    pub fn describe_steps(&self, offset: usize, limit: usize) -> Vec<Value> {
        self.steps.iter().skip(offset).take(limit).map(|step| {
            let mut inputs = json!({});
            for (port, binding) in &step.inputs {
                let mut value = self.describe_binding(binding);
                value["type"] = json!(step.task.inputs()[port]);
                inputs[port] = value;
            }
            let mut result = json!({
                "id": step.id, "kind": step.task.kind(), "output": step.task.output(),
                "inputs": inputs, "may_skip": step.may_skip,
                "dependencies": step.dependencies.iter().map(|&i| &self.steps[i].id).collect::<Vec<_>>(),
                "gates": step.gates.iter().map(|b| self.describe_binding(b)).collect::<Vec<_>>(),
                "max_steps": step.max_steps, "timeout_ms": step.task.timeout_ms(),
                "effects": step.effects(), "has_rollback": step.task.compensate().is_some(),
            });
            if let Some(arm) = &step.last_feedback {
                result["last_feedback"] = json!(arm);
            }
            if let Some(role) = step.repeat {
                result["repeat"] = json!(match role {
                    RepeatRole::Internal => "internal",
                    RepeatRole::FinalEnd => "final_end",
                });
            }
            if let Primitive::Decision(d) = &step.task {
                result["arms"] = json!(d.output_names());
                result["exclusive"] = json!(d.exclusive());
            }
            result
        }).collect()
    }

    fn describe_binding(&self, binding: &Binding) -> Value {
        match binding {
            Binding::Initial(initial) => json!({"initial":initial}),
            Binding::Steps(choices) => json!({"sources": choices.iter().map(|c| {
                let id = &self.steps[c.index].id;
                c.port(self).map_or_else(|| id.clone(), |port| format!("{id}.{port}"))
            }).collect::<Vec<_>>() }),
        }
    }
}

impl Step {
    fn effects(&self) -> Vec<&'static str> {
        let mut effects = Vec::new();
        match &self.task {
            Primitive::Shell(_) => effects.push("shell"),
            Primitive::Claude(_) | Primitive::Pi(_) | Primitive::Codex(_) => effects.push("agent"),
            Primitive::Decision(Decision::Model { .. }) => effects.push("provider"),
            Primitive::FileInput(_) => effects.push("read_file"),
            task if task.destination().is_some() => effects.push(if task.overwrite() {
                "replace_file"
            } else {
                "write_file"
            }),
            _ => {}
        }
        if self.task.compensate().is_some() {
            effects.push("rollback_shell");
        }
        effects
    }
}
