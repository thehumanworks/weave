use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};

use crate::model::{Definition, Package, Ports, Primitive, Workflow};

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

    /// Copy the selection plus its output. Share inputs by exact endpoint,
    /// including decision arm. Insert under a fresh name and call
    /// `draft()` to check the new definition in context before applying the edit.
    pub fn package(&self, output: &str, members: &BTreeSet<String>) -> Result<Definition> {
        let draft = self.draft()?;
        let mut selected = members.clone();
        selected.insert(output.to_owned());
        for id in &selected {
            ensure!(draft.outputs.contains_key(id), "unknown node {id}");
        }
        ensure!(
            !matches!(
                self.primitive(&self.node(output).unwrap().task),
                Some(Primitive::Decision(_))
            ),
            "package output must be an ordinary .out sink. Add a Join after the Decision"
        );
        let nodes = self
            .nodes
            .iter()
            .filter(|n| selected.contains(&n.id))
            .cloned()
            .collect();
        let mut inputs = Ports::new();
        let mut edges = Vec::new();
        // Reserve existing single-output names first. Allocate the other
        // names in endpoint order so reordering edges cannot rebind inputs.
        let mut endpoints = BTreeMap::new();
        for edge in &self.edges {
            let sender = node_id(&edge.from);
            if selected.contains(node_id(&edge.to)) && !selected.contains(sender) {
                let (_, arm) = edge.from.split_once('.').unwrap();
                let name = if matches!(
                    self.primitive(&self.node(sender).unwrap().task),
                    Some(Primitive::Decision(_))
                ) {
                    None
                } else {
                    inputs.insert(sender.to_owned(), draft.outputs[sender]);
                    Some(sender.to_owned())
                };
                endpoints.insert((sender, arm), name);
            }
        }
        for (&(sender, arm), name) in &mut endpoints {
            if name.is_some() {
                continue;
            }
            let mut base = format!("{sender}_{arm}");
            base.truncate(64);
            let mut key = base.clone();
            let mut n = 2;
            while inputs.contains_key(&key) {
                let suffix = format!("_{n}");
                base.truncate(64 - suffix.len());
                key = format!("{base}{suffix}");
                n += 1;
            }
            inputs.insert(key.clone(), draft.outputs[sender]);
            *name = Some(key);
        }
        for edge in &self.edges {
            if !selected.contains(node_id(&edge.to)) {
                continue;
            }
            let sender = node_id(&edge.from);
            let mut copy = edge.clone();
            if !selected.contains(sender) {
                let key = endpoints[&edge.from.split_once('.').unwrap()]
                    .as_ref()
                    .unwrap();
                copy.from = format!("input.{key}");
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
