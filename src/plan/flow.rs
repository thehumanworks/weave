//! First verify the forward DAG and its loop boundaries. Then emit a repeated
//! region at its end's position. All invariant inputs are available there,
//! and no earlier consumer can need the body: only the end has exits.
use super::*;

type Inputs<'a> = BTreeMap<&'a str, (&'a str, &'a str)>;

struct Graph<'a> {
    nodes: BTreeMap<&'a str, &'a Node>,
    incoming: BTreeMap<&'a str, Inputs<'a>>,
    // Kept separately from the DAG so an ordinary input named "again"
    // (e.g. on a shell) can never be used to evade cycle checking.
    feedback: BTreeMap<&'a str, (&'a str, &'a str)>,
}

#[derive(Clone, Copy)]
enum Control<'a> {
    Guarded {
        arm: &'a str,
    },
    Counted {
        index: usize,
        feedback: Option<(&'a str, DataType)>,
    },
}

struct Region<'a> {
    header: &'a str,
    control: Control<'a>,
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
            ensure!(n.id != "input", Issue::ReservedInput);
            ensure!(
                graph.nodes.insert(&n.id, n).is_none(),
                Issue::Duplicate(n.id.clone())
            );
            ensure!(n.max_steps != Some(0), Issue::InvalidLimit(n.id.clone()));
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
                .with_context(|| Issue::UnknownDefinition(n.id.clone()))?;
            check_ports(ports)?;
            graph.incoming.insert(&n.id, BTreeMap::new());
        }
        for edge in edges {
            let (dest, port) = endpoint(&edge.to)?;
            let target = graph
                .nodes
                .get(dest)
                .with_context(|| Issue::UnknownDestination(edge.to.clone()))?;
            ensure!(
                workflow.inputs(&target.task).unwrap().contains_key(port),
                Issue::UnknownInput(edge.to.clone())
            );
            let (src, output) = endpoint(&edge.from)?;
            if src == "input" {
                ensure!(
                    external.contains_key(output),
                    "unknown package input {}",
                    edge.from
                );
            } else {
                let source = graph
                    .nodes
                    .get(src)
                    .with_context(|| Issue::UnknownSource(edge.from.clone()))?;
                ensure!(
                    workflow.output_names(&source.task).contains(&output),
                    Issue::UnknownOutput(edge.from.clone())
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
                    Issue::Incompatible {
                        source: edge.from.clone(),
                        actual: decision.format(),
                        target: edge.to.clone(),
                        expected: *format,
                        feedback: true
                    }
                );
                graph.feedback.insert(dest, (src, output))
            } else {
                graph
                    .incoming
                    .get_mut(dest)
                    .unwrap()
                    .insert(port, (src, output))
            };
            ensure!(existing.is_none(), Issue::MultipleSources(edge.to.clone()));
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
                Issue::Incompatible {
                    source: format!("{src}.{out}"),
                    actual: source.ty,
                    target: format!("{id}.{port}"),
                    expected: want,
                    feedback: false,
                }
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
                // Blocked sinks also remain. Follow prerequisites until the
                // first repeated name to identify a cycle, excluding its tail.
                let mut current = *remaining.first().unwrap();
                let mut path = Vec::new();
                loop {
                    if let Some(start) = path.iter().position(|&n| n == current) {
                        bail!(Issue::Cycle(
                            path[start..]
                                .iter()
                                .rev()
                                .map(|&n: &&str| n.to_owned())
                                .collect()
                        ));
                    }
                    path.push(current);
                    current = self.incoming[current]
                        .values()
                        .find(|(src, _)| remaining.contains(src))
                        .unwrap()
                        .0;
                }
            };
            remaining.remove(id);
            order.push(id);
        }
        Ok(order)
    }

    fn check_repeat(
        &self,
        workflow: &Workflow,
        repeat: &'a Repeat,
    ) -> Result<Option<(&'a str, DataType)>> {
        let (start, end) = (repeat.start.as_str(), repeat.end.as_str());
        let first = self
            .nodes
            .get(start)
            .with_context(|| format!("unknown loop start {start}"))?;
        let last = self
            .nodes
            .get(end)
            .with_context(|| format!("unknown loop end {end}"))?;
        ensure!(
            repeat.repeats < MAX_STEPS as u32,
            "repeats must be below {MAX_STEPS}"
        );
        ensure!(
            !matches!(workflow.primitive(&last.task), Some(Primitive::Decision(_))),
            "loop end {end} must have a single out port"
        );
        let Some(target) = &repeat.feedback else {
            return Ok(None);
        };
        let (id, port) = endpoint(target)?;
        ensure!(
            id == start,
            "feedback {target} must target loop start {start}"
        );
        let ty = *workflow
            .inputs(&first.task)
            .unwrap()
            .get(port)
            .with_context(|| format!("unknown feedback input {target}"))?;
        ensure!(!ty.is_media(), "feedback {target} requires text or JSON");
        ensure!(
            !self.incoming[id].contains_key(port),
            "multiple sources for {target}"
        );
        Ok(Some((port, ty)))
    }

    fn regions(
        &self,
        workflow: &Workflow,
        order: &[&'a str],
        loops: &'a [Repeat],
    ) -> Result<BTreeMap<&'a str, Region<'a>>> {
        ensure!(loops.len() <= self.nodes.len(), "more loops than nodes");
        let mut boundaries = Vec::new();
        for (&header, &(end, arm)) in &self.feedback {
            let Some(Primitive::Loop { max_iterations, .. }) =
                workflow.primitive(&self.nodes[header].task)
            else {
                unreachable!("checked feedback target")
            };
            boundaries.push((header, end, *max_iterations, Control::Guarded { arm }));
        }
        for (index, repeat) in loops.iter().enumerate() {
            let (start, end) = (repeat.start.as_str(), repeat.end.as_str());
            let feedback = self.check_repeat(workflow, repeat)?;
            boundaries.push((
                start,
                end,
                repeat.repeats + 1,
                Control::Counted { index, feedback },
            ));
        }
        let mut regions = BTreeMap::new();
        let mut claimed = BTreeSet::new();
        for (header, end, rounds, control) in boundaries {
            let mut ancestors = BTreeSet::from([end]);
            for &id in order.iter().rev() {
                if ancestors.contains(id) {
                    ancestors.extend(self.incoming[id].values().map(|&(src, _)| src));
                }
            }
            ensure!(
                ancestors.contains(header),
                "loop end {end} is not downstream of start {header}"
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
                    if matches!(control, Control::Counted { .. }) {
                        ensure!(
                            !matches!(
                                workflow.primitive(&self.nodes[id].task),
                                Some(Primitive::Loop { .. })
                            ),
                            "nested loops at {id}"
                        );
                    }
                    body.push(id);
                }
            }
            for (&dest, ports) in &self.incoming {
                for &(src, output) in ports.values() {
                    if let Control::Guarded { arm } = control {
                        ensure!(
                            (src, output) != (end, arm),
                            "feedback arm {end}.{arm} cannot also exit the loop"
                        );
                    }
                    ensure!(
                        !members.contains(src) || members.contains(dest) || src == end,
                        "wire {src}.{output} → {dest} bypasses loop {header} exit {end}"
                    );
                }
            }
            ensure!(
                rounds > 0 && rounds as usize <= MAX_STEPS / body.len(),
                "Loop {header} must have at least one pass and expansion cannot exceed {MAX_STEPS} steps"
            );
            regions.insert(
                end,
                Region {
                    header,
                    control,
                    rounds,
                    body,
                },
            );
        }
        Ok(regions)
    }
}

impl Region<'_> {
    fn start_pass(
        &self,
        previous: Option<&Source>,
        required: &mut BTreeSet<Binding>,
        bindings: &mut Sources,
    ) {
        let Control::Counted { feedback, .. } = self.control else {
            return; // A guarded Loop already has its seed or feedback arm.
        };
        // A Join with an active invariant must still wait for the previous
        // End, even when there is no feedback port.
        if let Some(source) = previous {
            required.insert(source.binding.clone());
        }
        if let Some((port, ty)) = feedback {
            let initial = if ty == DataType::Json { "{}" } else { "" };
            bindings.insert(
                port.into(),
                previous.cloned().unwrap_or(Source {
                    binding: Binding::Initial(initial),
                    ty,
                }),
            );
        }
    }

    fn finish_pass(
        &self,
        steps: &mut [Step],
        first: usize,
        round: u32,
        id: &str,
        end: &Source,
    ) -> Result<Option<Candidate>> {
        let output = &end.binding.candidates()[0];
        match self.control {
            Control::Guarded { arm } => {
                if round == self.rounds {
                    steps[output.index].last_feedback = Some(arm.into());
                }
                Ok(Some(output.clone()))
            }
            Control::Counted { feedback, .. } => {
                if let Some((port, ty)) = feedback {
                    ensure!(
                        end.ty == ty,
                        Issue::Incompatible {
                            source: format!("{id}.out"),
                            actual: end.ty,
                            target: format!("{}.{port}", self.header),
                            expected: ty,
                            feedback: true
                        }
                    );
                }
                for step in &mut steps[first..] {
                    step.repeat = Some(RepeatRole::Internal);
                }
                if round == self.rounds {
                    steps[output.index].repeat = Some(RepeatRole::FinalEnd);
                }
                Ok(None)
            }
        }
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
        let loops = if prefix.is_empty() {
            self.workflow.loops.as_slice()
        } else {
            &[]
        };
        let regions = graph.regions(self.workflow, &order, loops)?;
        let feedback: BTreeSet<_> = loops.iter().filter_map(|r| r.feedback.as_deref()).collect();
        self.missing.extend(
            missing
                .into_iter()
                .filter(|port| !feedback.contains(port.as_str())),
        );
        for region in regions.values() {
            if let Control::Counted { index, .. } = region.control {
                self.repeat_members
                    .extend(region.body.iter().map(|&node| (node.to_owned(), index)));
            }
        }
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
                    let mut bindings =
                        graph.bindings(self.workflow, name, round, external, &done)?;
                    if let Some(region) = region
                        && name == region.header
                    {
                        region.start_pass(done.get(id), &mut required, &mut bindings);
                    }
                    let mut path = format!("{prefix}{name}");
                    if region.is_some() {
                        path.push_str(&format!("/@{round}"));
                    }
                    let entry = self.steps.len();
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
                    .with_context(|| NodeSite(path.clone()))?;
                    if let Some(region) = region {
                        let start = name == region.header;
                        let end = name == id;
                        if end {
                            // A skipped consumer can hide an unfinished producer.
                            // Hold every effect inside End until the body settles.
                            for step in &mut self.steps[entry..] {
                                step.dependencies.extend(first..entry);
                            }
                        }
                        if start || end {
                            // A package boundary includes all its internal work.
                            let output = source.binding.candidates()[0].index;
                            self.steps[output].dependencies.extend(entry..output);
                        }
                        if start {
                            required.insert(source.binding.clone());
                        }
                    }
                    done.insert(name.into(), source);
                }
                if let Some(region) = region
                    && let Some(exit) =
                        region.finish_pass(&mut self.steps, first, round, id, &done[id])?
                {
                    exits.push(exit);
                }
            }
            // Only guarded loops have alternative exits. Counted loops
            // leave the most recent End in place, even if it will skip.
            if !exits.is_empty() {
                done.get_mut(id).unwrap().binding = Binding::Steps(exits);
            }
        }
        Ok(done)
    }
}
