//! Copy original text, never wrapped rows, previews or media descriptors.
use super::*;
use weave::model::Primitive;

impl Editor {
    fn result_or_literal<'a>(&'a self, node: &'a Node) -> Option<&'a str> {
        if let Some(text) = self.live.output(&node.id) {
            return Some(text);
        }
        match self.graph().primitive(&node.task)? {
            Primitive::TextInput { value } => Some(value),
            Primitive::JsonInput { value } => Some(value.as_str()),
            _ => None,
        }
    }

    fn primary_text(&self) -> Option<&str> {
        if let Mode::Review(panel) = &self.mode {
            return panel.command.as_deref();
        }
        if let Mode::Binding(panel) = &self.mode {
            return panel.value.as_deref();
        }
        if let Mode::Edit(_, input) = &self.mode {
            return Some(input.value());
        }
        if !matches!(self.mode, Mode::Canvas | Mode::Inspect) {
            return None;
        }
        let n = self.selected().ok()?;
        if let Some((_, id)) = &self.cause {
            return self.live.records.get(id)?.state.output();
        }
        if !self.live.run_id.is_empty() || self.live.running() {
            return self.live.output(&n.id);
        }
        self.result_or_literal(n).or_else(|| {
            let p = self.graph().primitive(&n.task)?;
            p.is_process().then(|| p.instruction())
        })
    }

    // Look up by stable label, not row: the run can finish with this menu open.
    fn blocks(&self) -> Result<Vec<(String, &str)>> {
        let node = self.selected()?;
        let mut blocks = Vec::new();
        if let Some(p) = self.graph().primitive(&node.task) {
            let label = match p {
                Primitive::Shell(_) => Some("Command"),
                Primitive::JsonInput { .. } if self.live.event_input.as_ref() == Some(&node.id) => {
                    Some("Manual sample")
                }
                Primitive::TextInput { .. } | Primitive::JsonInput { .. } => Some("Literal input"),
                _ if p.agent().is_some() => Some("Prompt"),
                _ => None,
            };
            if let Some(label) = label {
                blocks.push((label.into(), p.instruction()));
            }
            if let Some(example) = p.agent().and_then(|a| a.output_example.as_ref()) {
                blocks.push(("JSON example".into(), example.as_str()));
            }
            if let Some(command) = p.compensate() {
                blocks.push(("Rollback command".into(), command));
            }
        }
        // Draft connections may offer a literal. Once a run starts the
        // only authority for an input is a saved, resolved binding.
        if self.live.run_id.is_empty() && !self.live.running() {
            for edge in &self.graph().edges {
                if let Some((target, port)) = edge.to.split_once('.')
                    && target == node.id
                    && let Some((id, _)) = edge.from.split_once('.')
                    && let Some(source) = self.graph().node(id)
                    && let Some(value) = self.result_or_literal(source)
                {
                    blocks.push((format!("Input {port} ← {}", edge.from), value));
                }
            }
        }
        for (id, record) in self.inspected_steps(&node.id) {
            if let Some(step) = self.live.bindings.get(id) {
                for (port, input) in &step.inputs {
                    if let Some(value) = &input.value {
                        let key = if id == node.id {
                            port.clone()
                        } else {
                            format!("{id}.{port}")
                        };
                        // A long key can look identical to its neighbour.
                        // Require the full Saved inputs view before Copy.
                        if key.len() <= 17 {
                            blocks.push((format!("Input {key} ← {}", input.origin()), value));
                        }
                    }
                }
            }
            if let Some(text) = record.state.output() {
                let label = if self.live.event_input.as_deref() == Some(id) {
                    format!("Saved event · {id}")
                } else {
                    format!("Output · {id}")
                };
                blocks.push((label, text));
            }
            if let Some(error) = record.state.error() {
                blocks.push((format!("Error · {id}"), error));
            }
            if !record.stderr.is_empty() {
                blocks.push((format!("Diagnostics · {id}"), &record.stderr));
            }
            if let Some(text) = self.live.rollback.get(id).and_then(|r| r.state.output()) {
                blocks.push((format!("Rollback output · {id}"), text));
            }
        }
        Ok(blocks)
    }

    pub(super) fn choose_block(&mut self) -> Result<()> {
        let mut menu = Menu::new("Copy a text block");
        menu.parent = Parent::Inspector;
        if self.has_inputs() {
            menu.title = "Inspect or copy".into();
            menu.add('b', "Saved inputs", Action::SavedInputs);
        }
        for (label, _) in self.blocks()? {
            menu.add(' ', label.clone(), Action::CopyBlock(label));
        }
        ensure!(!menu.items.is_empty(), "No text to copy");
        self.menu(menu);
        Ok(())
    }

    pub(super) fn copy(&mut self, block: Option<&str>) -> Result<()> {
        let text = if let Some(label) = block {
            self.blocks()?
                .into_iter()
                .find(|(name, _)| name == label)
                .map(|(_, text)| text)
        } else {
            self.primary_text()
        }
        .ok_or_else(|| anyhow::anyhow!("No text to copy"))?;
        let message = weave::terminal::copy(text)?;
        if block.is_some() {
            self.mode = Mode::Inspect;
        }
        self.notice(message);
        Ok(())
    }
}
