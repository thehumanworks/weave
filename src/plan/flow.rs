//! First verify the forward DAG and its loop boundaries. Then emit a repeated
//! region at its decision's position. All invariant inputs are available there,
//! and no earlier consumer can need the body: only the decision has exits.
use super::*;

type Inputs<'a> = BTreeMap<&'a str, (&'a str, &'a str)>;

struct Graph<'a> {
    nodes: BTreeMap<&'a str, &'a Node>,
    incoming: BTreeMap<&'a str, Inputs<'a>>,
    // Kept separately from the DAG so an ordinary input named "again"
    // (e.g. on a shell) can never be used to evade cycle checking.
    feedback: BTreeMap<&'a str, (&'a str, &'a str)>,
}

struct Region<'a> {
    header: &'a str,
    arm: &'a str,
    rounds: u32,
    body: Vec<&'a str>,
}

impl<'a> Graph<'a> {
    fn check(
        workflow: &Workflow,
        nodes: &'a [Node],
        edges: &'a [Edge],
        external: &Sources,
    ) -> Result<Self> {
        ensure!(nodes.len() <= MAX_STEPS, "more than {MAX_STEPS} nodes");
        let mut graph = Self {
            nodes: BTreeMap::new(),
            incoming: BTreeMap::new(),
            feedback: BTreeMap::new(),
        };
        for n in nodes {
            identifier(&n.id)?;
            ensure!(n.id != "input", "the node name 'input' is reserved");
            ensure!(
                graph.nodes.insert(&n.id, n).is_none(),
                "duplicate node {}",
                n.id
            );
            ensure!(
                n.max_steps != Some(0),
                "{} max_steps must be positive",
                n.id
            );
            if let Some(pos) = n.position {
                ensure!(
                    [pos.x, pos.y]
                        .iter()
                        .all(|v| (-WORLD_LIMIT..=WORLD_LIMIT).contains(v)),
                    "{} position is outside ±{WORLD_LIMIT}",
                    n.id
                );
            }
            let ports = workflow
                .inputs(&n.task)
                .with_context(|| format!("{} uses an unknown definition", n.id))?;
            check_ports(ports)?;
            graph.incoming.insert(&n.id, BTreeMap::new());
        }
        for edge in edges {
            let (dest, port) = endpoint(&edge.to)?;
            let target = graph
                .nodes
                .get(dest)
                .with_context(|| format!("unknown destination {}", edge.to))?;
            ensure!(
                workflow.inputs(&target.task).unwrap().contains_key(port),
                "unknown input {}",
                edge.to
            );
            let (src, output) = endpoint(&edge.from)?;
            if src == "input" {
                ensure!(
                    external.contains_key(output),
                    "unknown package input {}",
                    edge.from
                );
            } else {
                ensure!(
                    graph
                        .nodes
                        .get(src)
                        .is_some_and(|n| workflow.output_names(&n.task).contains(&output)),
                    "unknown output {}",
                    edge.from
                );
            }
            let existing = if port == "again"
                && let Some(Primitive::Loop { format, .. }) = workflow.primitive(&target.task)
            {
                let Some(Primitive::Decision(decision)) = graph
                    .nodes
                    .get(src)
                    .and_then(|source| workflow.primitive(&source.task))
                else {
                    bail!("{} feedback must come from an exclusive Decision", edge.to);
                };
                ensure!(
                    decision.exclusive(),
                    "{} feedback requires an exclusive Decision",
                    edge.to
                );
                ensure!(
                    *format == decision.format(),
                    "incompatible feedback {} → {}",
                    edge.from,
                    edge.to
                );
                graph.feedback.insert(dest, (src, output))
            } else {
                graph
                    .incoming
                    .get_mut(dest)
                    .unwrap()
                    .insert(port, (src, output))
            };
            ensure!(existing.is_none(), "multiple sources for {}", edge.to);
        }
        Ok(graph)
    }

    // Check the logical ports once, before any rounds are expanded.
    fn missing(&self, workflow: &Workflow) -> Vec<String> {
        let mut missing = Vec::new();
        for (&id, node) in &self.nodes {
            let ports = workflow.inputs(&node.task).unwrap();
            if ports.is_empty()
                && matches!(workflow.primitive(&node.task), Some(Primitive::Join { .. }))
            {
                missing.push(format!("{id} (Join needs an input)"));
            }
            for port in ports.keys() {
                if !self.incoming[id].contains_key(port.as_str())
                    && !(port == "again" && self.feedback.contains_key(id))
                {
                    missing.push(format!("{id}.{port}"));
                }
            }
        }
        missing
    }

    fn bindings(
        &self,
        workflow: &Workflow,
        id: &str,
        round: u32,
        external: &Sources,
        done: &Sources,
    ) -> Result<Sources> {
        if round > 1
            && let Some(&(decision, arm)) = self.feedback.get(id)
        {
            // The seed is outside this round. Only the preceding decision
            // can supply the new state, and its type was checked above.
            return Ok(Sources::from([("again".into(), done[decision].arm(arm))]));
        }
        let mut bindings = Sources::new();
        let ports = workflow.inputs(&self.nodes[id].task).unwrap();
        for (&port, &(src, out)) in &self.incoming[id] {
            let source = if src == "input" {
                external[out].clone()
            } else if matches!(
                workflow.primitive(&self.nodes[src].task),
                Some(Primitive::Decision(_))
            ) {
                done[src].arm(out)
            } else {
                done[src].clone()
            };
            let want = ports[port];
            ensure!(
                source.ty == want,
                "incompatible {src}.{out} ({:?}) → {id}.{port} ({want:?})",
                source.ty
            );
            bindings.insert(port.into(), source);
        }
        Ok(bindings)
    }

    fn order(&self) -> Result<Vec<&'a str>> {
        let mut remaining: BTreeSet<_> = self.nodes.keys().copied().collect();
        let mut order = Vec::new();
        // Preserve stable ID tie-breaking for old plans and snapshots.
        while !remaining.is_empty() {
            let Some(&id) = remaining.iter().find(|&&id| {
                self.incoming[id]
                    .values()
                    .all(|(src, _)| !remaining.contains(src))
            }) else {
                bail!(
                    "dependency cycle involving {}",
                    remaining.into_iter().collect::<Vec<_>>().join(", ")
                );
            };
            remaining.remove(id);
            order.push(id);
        }
        Ok(order)
    }

    fn regions(
        &self,
        workflow: &Workflow,
        order: &[&'a str],
    ) -> Result<BTreeMap<&'a str, Region<'a>>> {
        let mut regions = BTreeMap::new();
        let mut claimed = BTreeSet::new();
        for (&header, &(decision, arm)) in &self.feedback {
            let Some(Primitive::Loop { max_iterations, .. }) =
                workflow.primitive(&self.nodes[header].task)
            else {
                unreachable!("checked feedback target")
            };
            let mut ancestors = BTreeSet::from([decision]);
            for &id in order.iter().rev() {
                if ancestors.contains(id) {
                    ancestors.extend(self.incoming[id].values().map(|&(src, _)| src));
                }
            }
            ensure!(
                ancestors.contains(header),
                "feedback {decision}.{arm} is not downstream of Loop {header}"
            );
            let mut members = BTreeSet::from([header]);
            let mut body = Vec::new();
            for &id in order {
                if ancestors.contains(id)
                    && self.incoming[id]
                        .values()
                        .any(|(src, _)| members.contains(src))
                {
                    members.insert(id);
                }
                if members.contains(id) {
                    ensure!(claimed.insert(id), "overlapping or nested loops at {id}");
                    body.push(id);
                }
            }
            for (&dest, ports) in &self.incoming {
                for &(src, output) in ports.values() {
                    ensure!(
                        (src, output) != (decision, arm),
                        "feedback arm {decision}.{arm} cannot also exit the loop"
                    );
                    ensure!(
                        !members.contains(src) || members.contains(dest) || src == decision,
                        "wire {src}.{output} → {dest} bypasses Loop {header} exit Decision {decision}"
                    );
                }
            }
            ensure!(
                *max_iterations > 0 && *max_iterations as usize <= MAX_STEPS / body.len(),
                "Loop {header} max_iterations must be positive and expansion cannot exceed {MAX_STEPS} steps"
            );
            regions.insert(
                decision,
                Region {
                    header,
                    arm,
                    rounds: *max_iterations,
                    body,
                },
            );
        }
        Ok(regions)
    }
}

impl Compiler<'_> {
    pub(super) fn scope(
        &mut self,
        nodes: &[Node],
        edges: &[Edge],
        prefix: &str,
        external: &Sources,
        gates: &BTreeSet<Binding>,
    ) -> Result<Sources> {
        let graph = Graph::check(self.workflow, nodes, edges, external)?;
        let order = graph.order()?;
        let missing = graph.missing(self.workflow);
        if !prefix.is_empty()
            && let Some(port) = missing.first()
        {
            bail!("unconnected package input {prefix}{port}");
        }
        self.missing.extend(missing);
        let regions = graph.regions(self.workflow, &order)?;
        ensure!(
            regions.is_empty() || !prefix.contains("/@"),
            "nested loops in {prefix}"
        );
        let repeated: BTreeSet<_> = regions
            .values()
            .flat_map(|r| r.body.iter().copied())
            .collect();
        let mut done = Sources::new();
        for id in order {
            if repeated.contains(id) && !regions.contains_key(id) {
                continue;
            }
            let region = regions.get(id);
            let rounds = region.map_or(1, |r| r.rounds);
            let body = region.map_or(std::slice::from_ref(&id), |r| r.body.as_slice());
            let mut exits = Vec::new();
            for round in 1..=rounds {
                let first = self.steps.len();
                let mut required = gates.clone();
                for &name in body {
                    let node = graph.nodes[name];
                    let bindings = graph.bindings(self.workflow, name, round, external, &done)?;
                    let mut path = format!("{prefix}{name}");
                    if region.is_some() {
                        path.push_str(&format!("/@{round}"));
                    }
                    let source = match &node.task {
                        Task::Primitive(p) => {
                            self.primitive(&path, p, &bindings, &required, node.max_steps)
                        }
                        Task::Use { name } => self.instantiate(
                            name,
                            &self.workflow.definitions[name],
                            &path,
                            &bindings,
                            &required,
                            node.max_steps,
                        ),
                    }
                    .with_context(|| format!("node {path}"))?;
                    // An invariant input must never let a Join (or a package
                    // containing one) start an inactive round on its own.
                    if region.is_some_and(|r| name == r.header) {
                        required.insert(source.binding.clone());
                    }
                    done.insert(name.into(), source);
                }
                if let Some(region) = region {
                    let decision = done[id].binding.0[0].clone();
                    // A skipped consumer can let a Join finish before a
                    // producer in the same round. Closing requires every
                    // body member to settle, including expanded packages.
                    // The same dependencies reopen the close on repair.
                    self.steps[decision.index]
                        .dependencies
                        .extend(first..decision.index);
                    if round == rounds {
                        self.steps[decision.index].last_feedback = Some(region.arm.into());
                    }
                    exits.push(decision);
                }
            }
            if region.is_some() {
                done.get_mut(id).unwrap().binding = Binding(exits);
            }
        }
        Ok(done)
    }
}
