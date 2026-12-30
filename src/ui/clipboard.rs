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
        if let Mode::Edit(_, input) = &self.mode {
            return Some(input.value());
        }
        if !matches!(self.mode, Mode::Canvas | Mode::Inspect) {
            return None;
        }
        let n = self.selected().ok()?;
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
        for (id, record) in self.live.details(&node.id) {
            if let Some(text) = record.state.output() {
                blocks.push((format!("Output · {id}"), text));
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
