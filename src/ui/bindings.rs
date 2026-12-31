//! Read a single saved binding. Retain the original for explicit copy and
//! escape control characters before wrapping it for terminal display.
use super::*;
use std::sync::Arc;
use weave::engine::{BoundInput, StepInputs};

pub(super) struct Panel {
    pub menu: Menu,
    pub heading: String,
    pub escaped: String,
    pub detail: String,
    pub value: Option<Arc<str>>,
}

impl Editor {
    pub(super) fn has_inputs(&self) -> bool {
        let Ok(node) = self.selected() else {
            return false;
        };
        self.live.bindings.values().any(|step| {
            let selected = match &self.cause {
                Some((_, id)) => step.step.as_ref() == id,
                None => step.step.split('/').next() == Some(node.id.as_str()),
            };
            selected && (!step.inputs.is_empty() || !step.gates.is_empty())
        })
    }

    fn ports(&self) -> Result<impl Iterator<Item = (&StepInputs, &str, &BoundInput)>> {
        let id = &self.selected()?.id;
        Ok(self
            .inspected_steps(id)
            .into_iter()
            .filter_map(|(name, _)| self.live.bindings.get(name))
            .flat_map(|step| {
                step.inputs
                    .iter()
                    .map(move |(port, input)| (step, port.as_str(), input))
                    .chain(step.gates.iter().map(move |input| (step, "[gate]", input)))
            }))
    }

    pub(super) fn choose_inputs(&mut self) -> Result<()> {
        let mut menu = Menu::new("Saved inputs");
        menu.parent = Parent::Inspector;
        for (index, (step, port, input)) in self.ports()?.enumerate() {
            let name = if step.step.as_ref() == self.selected()?.id {
                port.to_owned()
            } else {
                format!("{}.{port}", step.step)
            };
            menu.add(
                ' ',
                format!("{name} · {} ← {}", input.status, input.origin()),
                Action::InspectInput(index),
            );
        }
        ensure!(!menu.items.is_empty(), "No saved inputs");
        self.menu(menu);
        Ok(())
    }

    pub(super) fn show_input(&mut self, index: usize) -> Result<()> {
        let (step, port, input) = self
            .ports()?
            .nth(index)
            .ok_or_else(|| anyhow::anyhow!("Saved input changed"))?;
        let mut name = port.to_owned();
        if let Some(ty) = input.format {
            name.push_str(&format!(" · {}", ty.name()));
        }
        if let Some(n) = input.bytes {
            name.push_str(&format!(" · {n} B"));
        }
        let heading = format!(
            "{name}\n← {}\n{}\n{} · {}",
            input.origin(),
            input.status,
            step.step,
            step.status
        );
        let source = match (input.source_attempt, input.source_status) {
            (Some(n), Some(status)) => format!("Source · {status} · attempt {n}\n"),
            _ => String::new(),
        };
        let mut detail = format!(
            "\n{source}Forward · attempt {}\nRun {}\nRevision {}",
            step.attempt, self.live.run_id, self.live.revision
        );
        for cause in &step.blocked_by {
            detail.push_str(&format!("\nBlocked by {cause}"));
        }
        let value = input.value.clone();
        let escaped = if let Some(text) = &value {
            format!("{text:?}")
        } else if input.format.is_none() {
            "Control only".into()
        } else if input.bytes.is_some() {
            "Media metadata only".into()
        } else {
            "No value".into()
        };
        let Mode::Menu(mut menu) = std::mem::take(&mut self.mode) else {
            anyhow::bail!("Open Saved inputs first");
        };
        menu.focus = index;
        self.mode = Mode::Binding(Panel {
            menu,
            heading,
            escaped,
            detail,
            value,
        });
        self.scroll = 0;
        Ok(())
    }
}
