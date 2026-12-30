use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};

use crate::model::{Definition, Package, Ports, Primitive, Workflow};

fn node_id(endpoint: &str) -> &str {
    endpoint.split_once('.').map_or(endpoint, |(id, _)| id)
}

impl Workflow {
    /// Upstream node IDs in the forward DAG, excluding feedback and the output itself.
    pub fn ancestors(&self, output: &str) -> BTreeSet<String> {
        let mut parents = BTreeMap::<_, Vec<_>>::new();
        for edge in self.edges.iter().filter(|e| !self.feedback(e)) {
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
            ensure!(
                !draft.repeat_members.contains_key(id),
                "{id} belongs to a counted loop. Package the nodes before adding the loop"
            );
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
        let incoming = self
            .edges
            .iter()
            .filter(|e| selected.contains(node_id(&e.to)));
        let mut endpoints = BTreeSet::new();
        for edge in incoming.clone() {
            let (sender, arm) = edge.from.split_once('.').unwrap();
            if !selected.contains(sender) {
                let named = matches!(
                    self.primitive(&self.node(sender).unwrap().task),
                    Some(Primitive::Decision(_))
                );
                endpoints.insert((named, sender, arm));
            }
        }
        let mut names = BTreeMap::new();
        for (named, sender, arm) in endpoints {
            let mut base = if named {
                format!("{sender}_{arm}")
            } else {
                sender.to_owned()
            };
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
            names.insert((sender, arm), key);
        }
        for edge in incoming {
            let mut copy = edge.clone();
            if let Some(key) = names.get(&edge.from.split_once('.').unwrap()) {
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
