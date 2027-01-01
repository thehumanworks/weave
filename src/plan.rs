//! Validation compiles the topology and checks the forward input contracts.
//! Packages become ordinary steps with qualified names and explicit dependencies.
mod diagnostic;
mod explain;
mod files;
mod flow;

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};

use crate::model::*;
pub use diagnostic::{Issue, NodeSite};
pub(crate) use files::check_outside_state;

pub const MAX_STEPS: usize = 256;

/// Immutable, topologically ordered and independent of the canvas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    // A saved topology can still be inspected and compensated if a stricter
    // input rule now prevents starting work. Never serialize this verdict.
    input_error: Option<String>,
    pub(crate) on_failure: OnFailure,
    pub(crate) steps: Vec<Step>,
    pub(crate) outputs: BTreeMap<String, usize>,
}

/// All candidates of a binding are mutually exclusive. Only wires leaving
/// a loop have multiple candidates, one per iteration in ascending order.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Binding {
    Steps(Vec<Candidate>),
    /// The first pass has a real input, but no producing occurrence.
    Initial(&'static str),
}

impl Binding {
    pub fn candidates(&self) -> &[Candidate] {
        match self {
            Self::Steps(steps) => steps,
            Self::Initial(_) => &[],
        }
    }
}

/// Used to keep historical results out of the published output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RepeatRole {
    Internal,
    FinalEnd,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Candidate {
    pub index: usize,
    pub arm: Option<String>,
}

impl Candidate {
    /// A counted region may start at a decision. Its completion gate
    /// watches the whole occurrence, without selecting one of its arms.
    pub(crate) fn port(&self, plan: &Plan) -> Option<&str> {
        self.arm.as_deref().or_else(|| {
            (!matches!(plan.steps[self.index].task, Primitive::Decision(_))).then_some("out")
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Step {
    pub id: String,
    pub task: Primitive,
    pub template: Option<crate::template::Template>,
    pub inputs: BTreeMap<String, Binding>,
    pub max_steps: Option<u32>,
    pub last_feedback: Option<String>,
    pub repeat: Option<RepeatRole>,
    pub may_skip: bool,
    // A subgraph starts as a unit. No internal root may run before *all*
    // its external inputs arrive, even if it consumes just a subset.
    pub gates: Vec<Binding>,
    pub dependencies: BTreeSet<usize>,
}

impl Step {
    /// Iterations share one launch budget, distinct from other instances of
    /// the same preset. User identifiers cannot contain the '@' marker.
    pub(crate) fn logical_id(&self) -> Cow<'_, str> {
        // Regions cannot nest. Only an occurrence of a package needs
        // allocation to reattach the path of a step inside the package.
        let Some((base, occurrence)) = self.id.split_once("/@") else {
            return Cow::Borrowed(&self.id);
        };
        match occurrence.split_once('/') {
            None => Cow::Borrowed(base),
            Some((_, inner)) => Cow::Owned(format!("{base}/{inner}")),
        }
    }

    pub(crate) fn in_scope(&self, from: Option<&str>) -> bool {
        from.is_none_or(|name| {
            let matches =
                |id: &str| id == name || id.strip_prefix(name).is_some_and(|s| s.starts_with('/'));
            matches(&self.id) || matches(&self.logical_id())
        })
    }

    pub(crate) fn needs_undo(&self) -> bool {
        self.task.is_process()
            || self.task.destination().is_some()
            || self.task.compensate().is_some()
    }
}

impl Plan {
    /// Callers with no native data-file grant must check this before
    /// filesystem preflight, including for expanded packages.
    pub fn uses_files(&self) -> bool {
        self.steps
            .iter()
            .any(|step| file_path(&step.task).is_some())
    }

    pub fn check_inputs(&self) -> Result<()> {
        if let Some(reason) = &self.input_error {
            bail!("{reason}");
        }
        Ok(())
    }

    /// Pure data nodes never leave an external effect to compensate.
    pub fn passive_steps(&self) -> impl Iterator<Item = &str> {
        self.steps
            .iter()
            .filter(|step| !step.needs_undo())
            .map(|step| step.id.as_str())
    }

    pub fn step_ids(&self) -> impl Iterator<Item = &str> {
        self.steps.iter().map(|step| step.id.as_str())
    }

    pub fn conditional_steps(&self) -> impl Iterator<Item = &str> {
        self.steps
            .iter()
            .filter(|step| step.may_skip)
            .map(|step| step.id.as_str())
    }

    pub fn len(&self) -> usize {
        self.steps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// Default display is disabled by any explicit result, even one inside
    /// a loop. Hiding the internal result must never reveal unrelated data.
    pub fn default_display_steps(&self) -> BTreeSet<&str> {
        if self.steps.iter().any(|s| s.task.is_result()) {
            return BTreeSet::new();
        }
        self.steps
            .iter()
            .filter(|s| s.repeat != Some(RepeatRole::Internal))
            .map(|s| s.id.as_str())
            .collect()
    }

    pub fn outputs(&self) -> impl Iterator<Item = (&str, &str)> {
        self.outputs
            .iter()
            .map(|(id, &i)| (id.as_str(), self.steps[i].id.as_str()))
    }
}

/// A draft may have unconnected ports. Every existing edge must still be sound.
#[derive(Debug)]
pub struct Draft {
    pub outputs: BTreeMap<String, DataType>,
    pub missing: Vec<String>,
    /// Top-level node ID to its counted loop in Workflow.loops.
    pub repeat_members: BTreeMap<String, usize>,
    destinations: BTreeMap<PathBuf, usize>,
}

fn destination_name(path: &Path) -> PathBuf {
    path.components()
        .filter(|part| *part != Component::CurDir)
        .collect()
}

impl Draft {
    pub fn writers(&self, path: &str) -> usize {
        self.destinations
            .get(&destination_name(Path::new(path)))
            .copied()
            .unwrap_or(0)
    }
}

#[derive(Clone)]
struct Source {
    // Empty only for a placeholder input while checking a package definition.
    binding: Binding,
    ty: DataType,
}

impl Source {
    fn placeholder(ty: DataType) -> Self {
        Self {
            binding: Binding::Steps(Vec::new()),
            ty,
        }
    }

    fn arm(&self, name: &str) -> Self {
        let mut source = self.clone();
        if let Binding::Steps(steps) = &mut source.binding {
            for candidate in steps {
                candidate.arm = Some(name.to_owned());
            }
        }
        source
    }
}

type Sources = BTreeMap<String, Source>;

struct Compiler<'a> {
    workflow: &'a Workflow,
    steps: Vec<Step>,
    stack: Vec<String>,
    missing: Vec<String>,
    config_bytes: usize,
    repeat_members: BTreeMap<String, usize>,
    destinations: BTreeMap<PathBuf, usize>,
}

impl Workflow {
    pub fn validate(&self) -> Result<Plan> {
        let plan = self.compile_plan()?;
        plan.check_inputs()?;
        Ok(plan)
    }

    pub(crate) fn compile_plan(&self) -> Result<Plan> {
        let (compiler, outputs) = self.check()?;
        ensure!(!outputs.is_empty(), "add at least one node");
        compiler.unique_destinations()?;
        ensure!(
            compiler.missing.is_empty(),
            "unconnected input(s): {}",
            compiler.missing.join(", ")
        );
        Ok(Plan {
            input_error: compiler.check_inputs().err().map(|e| format!("{e:#}")),
            on_failure: self.on_failure,
            steps: compiler.steps,
            outputs: outputs
                .into_iter()
                .map(|(id, source)| (id, source.binding.candidates().last().unwrap().index))
                .collect(),
        })
    }

    pub fn draft(&self) -> Result<Draft> {
        let (compiler, outputs) = self.check()?;
        Ok(Draft {
            outputs: outputs
                .into_iter()
                .map(|(id, source)| (id, source.ty))
                .collect(),
            missing: compiler.missing,
            repeat_members: compiler.repeat_members,
            destinations: compiler.destinations,
        })
    }

    fn check(&self) -> Result<(Compiler<'_>, Sources)> {
        self.check_version()?;
        crate::trigger::check(self)?;
        ensure!(self.definitions.len() <= 128, "more than 128 definitions");
        let compiler = || Compiler {
            workflow: self,
            steps: Vec::new(),
            missing: Vec::new(),
            stack: Vec::new(),
            config_bytes: 0,
            repeat_members: BTreeMap::new(),
            destinations: BTreeMap::new(),
        };
        // A typo in a library should not lie dormant until its first use.
        for (name, def) in &self.definitions {
            identifier(name)?;
            check_ports(def.inputs())?;
            ensure!(
                !matches!(def, Definition::Preset(Primitive::Join { inputs }) if inputs.is_empty()),
                "Join definition {name} requires at least one input"
            );
            let placeholder = def
                .inputs()
                .iter()
                .map(|(k, &ty)| (k.clone(), Source::placeholder(ty)))
                .collect();
            let mut definition = compiler();
            definition
                .instantiate(name, def, name, &placeholder, &BTreeSet::new(), None)
                .and_then(|_| definition.unique_destinations())
                .and_then(|_| definition.check_inputs())
                .with_context(|| format!("definition {name}"))?;
        }

        let mut c = compiler();
        let outputs = c.scope(
            &self.nodes,
            &self.edges,
            "",
            &Sources::new(),
            &BTreeSet::new(),
        )?;
        Ok((c, outputs))
    }
}

pub fn identifier(name: &str) -> Result<()> {
    ensure!(
        (1..=64).contains(&name.len())
            && name.bytes().enumerate().all(|(i, b)| b == b'_'
                || b.is_ascii_alphabetic()
                || (i > 0 && (b.is_ascii_digit() || b == b'-'))),
        "invalid name {name:?} (use a letter or _ first, then letters, digits, _ or -, max 64)"
    );
    Ok(())
}

fn check_ports(ports: &Ports) -> Result<()> {
    ensure!(
        ports.len() <= MAX_PORTS,
        "more than {MAX_PORTS} input ports"
    );
    for name in ports.keys() {
        identifier(name)?;
    }
    Ok(())
}

fn endpoint(s: &str) -> Result<(&str, &str)> {
    s.split_once('.')
        .with_context(|| format!("expected node.port, got {s:?}"))
}

fn file_path(task: &Primitive) -> Option<&Path> {
    match task {
        Primitive::FileInput(input) => Some(Path::new(&input.path)),
        _ => task.destination().map(Path::new),
    }
}

fn check_instruction(text: &str, shell: bool) -> Result<()> {
    ensure!(
        !text.trim().is_empty() && !text.contains('\0'),
        "empty instruction or NUL byte"
    );
    ensure!(
        !shell || text.len() <= MAX_COMMAND_BYTES,
        "shell command exceeds 96 KiB"
    );
    Ok(())
}

impl Compiler<'_> {
    fn instantiate(
        &mut self,
        name: &str,
        def: &Definition,
        path: &str,
        bindings: &Sources,
        gates: &BTreeSet<Binding>,
        max_steps: Option<u32>,
    ) -> Result<Source> {
        let g = match def {
            Definition::Preset(p) => return self.primitive(path, p, bindings, gates, max_steps),
            Definition::Graph(g) => g,
        };
        ensure!(
            max_steps.is_none(),
            "set max_steps on individual nodes inside a package"
        );
        ensure!(
            !self.stack.iter().any(|s| s == name),
            "recursive definition {name}"
        );
        ensure!(self.stack.len() < 16, "package nesting exceeds 16");
        self.stack.push(name.into());
        let mut all = gates.clone();
        all.extend(
            bindings
                .values()
                .filter(|v| !v.binding.candidates().is_empty())
                .map(|v| v.binding.clone()),
        );
        let mut inputs = bindings.clone();
        // During a draft check, a missing outer binding is not a missing
        // internal edge. Preserve its declared type through nested scopes.
        for (key, &ty) in &g.inputs {
            inputs.entry(key.clone()).or_insert(Source::placeholder(ty));
        }
        let outputs = self.scope(&g.nodes, &g.edges, &format!("{path}/"), &inputs, &all)?;
        self.stack.pop();
        let (id, port) = endpoint(&g.output)?;
        ensure!(
            port == "out"
                && g.nodes.iter().any(|n| n.id == id
                    && !matches!(
                        self.workflow.primitive(&n.task),
                        Some(Primitive::Decision(_))
                    )),
            "unknown package output {}",
            g.output
        );
        let used: BTreeSet<_> = g.edges.iter().map(|e| e.from.as_str()).collect();
        for key in g.inputs.keys() {
            ensure!(
                used.contains(format!("input.{key}").as_str()),
                "unused package input {key}"
            );
        }
        // The feedback edge alone cannot connect a repeated region to
        // the package's sink. Check the forward DAG only.
        let senders: BTreeSet<_> = g
            .edges
            .iter()
            .filter(|edge| {
                let (dest, port) = edge.to.split_once('.').unwrap();
                port != "again"
                    || !g.nodes.iter().any(|n| {
                        n.id == dest
                            && matches!(
                                self.workflow.primitive(&n.task),
                                Some(Primitive::Loop { .. })
                            )
                    })
            })
            .map(|edge| edge.from.split_once('.').unwrap().0)
            .collect();
        for node in outputs.keys() {
            ensure!(
                node == id || senders.contains(node.as_str()),
                "{node} does not feed {}",
                g.output
            );
        }
        Ok(outputs[id].clone())
    }

    // Definitions and executable plans must satisfy these additional checks.
    fn unique_destinations(&self) -> Result<()> {
        // Writer presets can share a path in the editor until detached.
        if let Some((path, _)) = self.destinations.iter().find(|(_, count)| **count > 1) {
            bail!("multiple writers target {path:?}");
        }
        Ok(())
    }

    fn check_inputs(&self) -> Result<()> {
        // A draft can wire a new If before its pointer is edited. Check
        // syntax during editing and the input contract before execution.
        for step in &self.steps {
            if let Primitive::Decision(Decision::If { pointer }) = &step.task
                && let Some(input) = step.inputs.get("in")
            {
                self.check_pointer(input, pointer)
                    .with_context(|| format!("node {}", step.id))?;
            }
        }
        Ok(())
    }

    fn primitive(
        &mut self,
        path: &str,
        p: &Primitive,
        bindings: &Sources,
        gates: &BTreeSet<Binding>,
        max_steps: Option<u32>,
    ) -> Result<Source> {
        match p {
            Primitive::Decision(decision) => {
                decision.validate()?;
                self.config_bytes += serde_json::to_vec(decision)?.len();
            }
            Primitive::Loop {
                format,
                max_iterations,
            } => {
                ensure!(!format.is_media(), "Loop requires text or JSON");
                ensure!(
                    (1..=MAX_STEPS as u32).contains(max_iterations),
                    "max_iterations must be 1..{MAX_STEPS}"
                );
            }
            Primitive::Join { inputs } => {
                ensure!(
                    inputs.values().all(|ty| !ty.is_media()),
                    "Join requires text or JSON"
                );
            }
            _ => {}
        }
        if let Some(example) = p.agent().and_then(|agent| agent.output_example.as_ref()) {
            crate::structured::validate(example)?;
            self.config_bytes += example.as_str().len();
        }
        let text = p.instruction();
        if let Some(file) = file_path(p) {
            ensure!(
                !text.trim().is_empty()
                    && !text.contains('\0')
                    && !text.ends_with('/')
                    && !text.ends_with("/.")
                    && file.file_name().is_some(),
                "expected a nonempty regular file path"
            );
            if p.is_writer() {
                *self.destinations.entry(destination_name(file)).or_default() += 1;
            }
        }
        if p.is_process() && p.inputs().values().any(|ty| ty.is_media()) {
            ensure!(
                matches!(p, Primitive::Shell(_)),
                "agents accept text and JSON only. Use a shell to convert media first"
            );
            ensure!(
                p.inputs().len() == 1 || p.is_template(),
                "multiple inputs with media need a shell stream selector such as {{{{clip.out}}}}"
            );
        }
        if p.is_process() {
            check_instruction(text, matches!(p, Primitive::Shell(_)))?;
        } else if matches!(p, Primitive::TextInput { .. } | Primitive::JsonInput { .. }) {
            ensure!(
                text.len() <= crate::process::STDOUT_LIMIT,
                "inline input exceeds 1 MiB"
            );
        }
        ensure!(
            p.destination().is_some() || !p.overwrite(),
            "overwrite requires an output path"
        );
        if let Some(command) = p.compensate() {
            check_instruction(command, true).context("invalid compensate command")?;
            self.config_bytes += command.len();
        }
        ensure!(
            p.timeout_ms()
                .is_none_or(|ms| (1..=86_400_000).contains(&ms)),
            "timeout_ms must be 1..86400000"
        );
        if let Some(level) = p.effort() {
            ensure!(
                p.effort_levels().contains(&level),
                "invalid {} reasoning effort: choose default or {}",
                p.kind(),
                p.effort_levels().join(", ")
            );
        }
        if p.agent().is_some_and(|a| a.service_tier.is_some()) {
            ensure!(
                p.supports_service_tier(),
                "service_tier requires an explicit Codex model supporting Standard and Fast"
            );
        }
        if let Some(model) = p.model() {
            ensure!(
                !model.starts_with('-')
                    && !model.trim().is_empty()
                    && !model.contains('\0')
                    && model.len() <= 512,
                "invalid model name"
            );
        }
        let index = self.steps.len();
        self.config_bytes += text.len();
        ensure!(
            index < MAX_STEPS && self.config_bytes <= 8 * 1024 * 1024,
            Issue::PlanLimit
        );
        let inputs: BTreeMap<_, _> = bindings
            .iter()
            .filter(|(_, v)| !matches!(&v.binding, Binding::Steps(steps) if steps.is_empty()))
            .map(|(k, v)| (k.clone(), v.binding.clone()))
            .collect();
        let mut candidates = gates
            .iter()
            .chain(inputs.values())
            .flat_map(Binding::candidates);
        let dependencies = candidates.clone().map(|c| c.index).collect();
        let may_skip = candidates.any(|c| c.arm.is_some() || self.steps[c.index].may_skip);
        self.steps.push(Step {
            id: path.to_owned(),
            template: crate::template::Template::compile(p)?,
            task: p.clone(),
            inputs,
            max_steps,
            last_feedback: None,
            repeat: None,
            may_skip,
            gates: gates.iter().cloned().collect(),
            dependencies,
        });
        Ok(Source {
            binding: Binding::Steps(vec![Candidate { index, arm: None }]),
            ty: p.output(),
        })
    }

    // Forwarding nodes and package boundaries preserve the exact value.
    // Check every statically known origin, including all loop exits.
    fn check_pointer(&self, binding: &Binding, pointer: &str) -> Result<()> {
        let mut pending = vec![(binding, pointer)];
        let mut seen = BTreeSet::new();
        while let Some((binding, pointer)) = pending.pop() {
            if let Binding::Initial(value) = binding {
                crate::structured::boolean_at(value, pointer).context("first feedback value")?;
            }
            for candidate in binding.candidates() {
                if !seen.insert((candidate.index, pointer)) {
                    continue;
                }
                let step = &self.steps[candidate.index];
                if let Some(example) = step.task.agent().and_then(|a| a.output_example.as_ref()) {
                    crate::structured::check_pointer(example, pointer)
                        .with_context(|| format!("input from {}", step.id))?;
                } else if let Primitive::JsonInput { value } = &step.task {
                    crate::structured::boolean_at(value.as_str(), pointer)
                        .with_context(|| format!("input from {}", step.id))?;
                } else if let Primitive::Join { inputs } = &step.task {
                    let first = pointer.strip_prefix('/').with_context(|| {
                        format!(
                            "Join {} returns an object. Point If at a boolean field",
                            step.id
                        )
                    })?;
                    // Join keys are identifiers, so none can contain escaped
                    // slash or tilde components of a JSON Pointer.
                    let key = first.split('/').next().unwrap();
                    let ty = inputs
                        .get(key)
                        .with_context(|| format!("Join {} has no input named {key:?}", step.id))?;
                    ensure!(
                        *ty == DataType::Json,
                        "Join {}.{key} supplies text. If requires a JSON boolean",
                        step.id
                    );
                    // A package placeholder has a declared type but no binding.
                    if let Some(input) = step.inputs.get(key) {
                        pending.push((input, &first[key.len()..]));
                    }
                } else if matches!(
                    step.task,
                    Primitive::Decision(_)
                        | Primitive::Loop { .. }
                        | Primitive::JsonOutput(_)
                        | Primitive::FileOutput(_)
                ) {
                    pending.extend(step.inputs.values().map(|input| (input, pointer)));
                }
            }
        }
        Ok(())
    }
}
