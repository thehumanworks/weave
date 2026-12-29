use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};

use crate::model::{Definition, Package, Ports, Workflow};

fn node_id(endpoint: &str) -> &str {
    endpoint.split_once('.').map_or(endpoint, |(id, _)| id)
}

impl Workflow {
    /// All upstream node IDs in a draft, excluding the output itself.
    pub fn ancestors(&self, output: &str) -> BTreeSet<String> {
        let mut parents = BTreeMap::<_, Vec<_>>::new();
        for edge in &self.edges {
            parents
                .entry(node_id(&edge.to))
                .or_default()
                .push(node_id(&edge.from));
        }
        let mut pending = vec![output];
        let mut seen = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if seen.insert(id) {
                pending.extend(parents.remove(id).unwrap_or_default());
            }
        }
        seen.remove(output);
        seen.into_iter().map(str::to_owned).collect()
    }

    /// Copy the selection plus its output. Each external sender has one output,
    /// so its ID names one shared input. Insert under a fresh name and call
    /// `draft()` to check the new definition in context before applying the edit.
    pub fn package(&self, output: &str, members: &BTreeSet<String>) -> Result<Definition> {
        let draft = self.draft()?;
        let mut selected = members.clone();
        selected.insert(output.to_owned());
        for id in &selected {
            ensure!(draft.outputs.contains_key(id), "unknown node {id}");
        }
        let nodes = self
            .nodes
            .iter()
            .filter(|n| selected.contains(&n.id))
            .cloned()
            .collect();
        let mut inputs = Ports::new();
        let mut edges = Vec::new();
        for edge in &self.edges {
            if !selected.contains(node_id(&edge.to)) {
                continue;
            }
            let sender = node_id(&edge.from);
            let mut copy = edge.clone();
            if !selected.contains(sender) {
                inputs.insert(sender.to_owned(), draft.outputs[sender]);
                copy.from = format!("input.{sender}");
            }
            edges.push(copy);
        }
        Ok(Definition::Graph(Package {
            inputs,
            nodes,
            edges,
            output: format!("{output}.out"),
        }))
    }
}
