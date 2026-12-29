//! Validation is compilation. Only a complete check can produce an executable Plan.
//! Packages become ordinary steps with qualified names and explicit dependencies.
mod files;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};

use crate::model::*;
pub(crate) use files::check_outside_state;

const MAX_STEPS: usize = 256;
const MAX_PORTS: usize = 32;

/// Immutable, topologically ordered and independent of the canvas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub(crate) on_failure: OnFailure,
    pub(crate) steps: Vec<Step>,
    pub(crate) outputs: BTreeMap<String, usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Step {
    pub id: String,
    pub task: Primitive,
    pub template: Option<crate::template::Template>,
    pub inputs: BTreeMap<String, usize>,
    // A subgraph starts as a unit. No internal root may run before *all*
    // its external inputs arrive, even if it consumes just a subset.
    pub dependencies: BTreeSet<usize>,
}

impl Step {
    pub(crate) fn needs_undo(&self) -> bool {
        self.task.is_process()
            || self.task.destination().is_some()
            || self.task.compensate().is_some()
    }
}

impl Plan {
    /// Pure data nodes never leave an external effect to compensate.
    pub fn passive_steps(&self) -> impl Iterator<Item = &str> {
        self.steps
            .iter()
            .filter(|step| !step.needs_undo())
            .map(|step| step.id.as_str())
    }

    pub fn len(&self) -> usize {
        self.steps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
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

#[derive(Clone, Copy)]
struct Source {
    // Only absent while checking an uninstantiated definition.
    step: Option<usize>,
    ty: DataType,
}

type Sources = BTreeMap<String, Source>;

struct Compiler<'a> {
    workflow: &'a Workflow,
    steps: Vec<Step>,
    stack: Vec<String>,
    missing: Vec<String>,
    config_bytes: usize,
    destinations: BTreeMap<PathBuf, usize>,
}

impl Workflow {
    pub fn validate(&self) -> Result<Plan> {
        let (compiler, outputs) = self.check()?;
        ensure!(!outputs.is_empty(), "add at least one node");
        compiler.unique_destinations()?;
        ensure!(
            compiler.missing.is_empty(),
            "unconnected input(s): {}",
            compiler.missing.join(", ")
        );
        Ok(Plan {
            on_failure: self.on_failure,
            steps: compiler.steps,
            outputs: outputs
                .into_iter()
                .map(|(id, source)| (id, source.step.unwrap()))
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
            destinations: compiler.destinations,
        })
    }

    fn check(&self) -> Result<(Compiler<'_>, Sources)> {
        self.check_version()?;
        ensure!(self.definitions.len() <= 128, "more than 128 definitions");
        let compiler = || Compiler {
            workflow: self,
            steps: Vec::new(),
            missing: Vec::new(),
            stack: Vec::new(),
            config_bytes: 0,
            destinations: BTreeMap::new(),
        };
        // A typo in a library should not lie dormant until its first use.
        for (name, def) in &self.definitions {
            identifier(name)?;
            check_ports(def.inputs())?;
            let placeholder = def
                .inputs()
                .iter()
                .map(|(k, &ty)| (k.clone(), Source { step: None, ty }))
                .collect();
            let mut definition = compiler();
            definition
                .instantiate(name, def, name, &placeholder, &BTreeSet::new())
                .and_then(|_| definition.unique_destinations())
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
    fn scope(
        &mut self,
        nodes: &[Node],
        edges: &[Edge],
        prefix: &str,
        external: &Sources,
        gates: &BTreeSet<usize>,
    ) -> Result<Sources> {
        ensure!(nodes.len() <= MAX_STEPS, "more than {MAX_STEPS} nodes");
        let mut remaining = BTreeMap::new();
        let mut incoming = BTreeMap::new();
        for n in nodes {
            identifier(&n.id)?;
            ensure!(n.id != "input", "the node name 'input' is reserved");
            ensure!(
                remaining.insert(n.id.as_str(), n).is_none(),
                "duplicate node {}",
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
            let ports = self
                .workflow
                .inputs(&n.task)
                .with_context(|| format!("{} uses an unknown definition", n.id))?;
            check_ports(ports)?;
            incoming.insert(n.id.as_str(), BTreeMap::new());
        }

        for edge in edges {
            let (dest, port) = endpoint(&edge.to)?;
            let target = remaining
                .get(dest)
                .with_context(|| format!("unknown destination {}", edge.to))?;
            ensure!(
                self.workflow
                    .inputs(&target.task)
                    .unwrap()
                    .contains_key(port),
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
                    remaining.contains_key(src) && output == "out",
                    "unknown output {}",
                    edge.from
                );
            }
            ensure!(
                incoming
                    .get_mut(dest)
                    .unwrap()
                    .insert(port, (src, output))
                    .is_none(),
                "multiple sources for {}",
                edge.to
            );
        }

        let mut done = Sources::new();
        while !remaining.is_empty() {
            // The bound on graph size keeps this simple scan small. Order is by
            // stable ID, including when the JSON arrays have been reordered.
            let Some((&id, _)) = remaining.iter().find(|(name, _)| {
                incoming[**name]
                    .values()
                    .all(|(src, _)| *src == "input" || done.contains_key(*src))
            }) else {
                bail!(
                    "dependency cycle involving {}",
                    remaining.keys().copied().collect::<Vec<_>>().join(", ")
                );
            };
            let node = remaining.remove(id).unwrap();
            let mut bindings = Sources::new();
            for (port, &want) in self.workflow.inputs(&node.task).unwrap() {
                let Some(&(src, out)) = incoming[id].get(port.as_str()) else {
                    ensure!(
                        prefix.is_empty(),
                        "unconnected package input {prefix}{id}.{port}"
                    );
                    self.missing.push(format!("{id}.{port}"));
                    continue;
                };
                let source = if src == "input" {
                    external[out]
                } else {
                    done[src]
                };
                ensure!(
                    source.ty == want,
                    "incompatible {src}.{out} ({:?}) → {id}.{port} ({want:?})",
                    source.ty
                );
                bindings.insert(port.clone(), source);
            }
            let path = format!("{prefix}{id}");
            let source = match &node.task {
                Task::Primitive(p) => self.primitive(&path, p, &bindings, gates),
                Task::Use { name } => self.instantiate(
                    name,
                    &self.workflow.definitions[name],
                    &path,
                    &bindings,
                    gates,
                ),
            }
            .with_context(|| format!("node {path}"))?;
            done.insert(id.into(), source);
        }
        Ok(done)
    }

    fn instantiate(
        &mut self,
        name: &str,
        def: &Definition,
        path: &str,
        bindings: &Sources,
        gates: &BTreeSet<usize>,
    ) -> Result<Source> {
        let g = match def {
            Definition::Preset(p) => return self.primitive(path, p, bindings, gates),
            Definition::Graph(g) => g,
        };
        ensure!(
            !self.stack.iter().any(|s| s == name),
            "recursive definition {name}"
        );
        ensure!(self.stack.len() < 16, "package nesting exceeds 16");
        self.stack.push(name.into());
        let mut all = gates.clone();
        all.extend(bindings.values().filter_map(|v| v.step));
        let mut inputs = bindings.clone();
        // During a draft check, a missing outer binding is not a missing
        // internal edge. Preserve its declared type through nested scopes.
        for (key, &ty) in &g.inputs {
            inputs
                .entry(key.clone())
                .or_insert(Source { step: None, ty });
        }
        let outputs = self.scope(&g.nodes, &g.edges, &format!("{path}/"), &inputs, &all)?;
        self.stack.pop();
        let (id, port) = endpoint(&g.output)?;
        ensure!(
            port == "out" && outputs.contains_key(id),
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
        // In a finite DAG a unique sink depends on every vertex.
        for node in outputs.keys() {
            ensure!(
                node == id || used.contains(format!("{node}.out").as_str()),
                "{node} does not feed {}",
                g.output
            );
        }
        Ok(outputs[id])
    }

    // Instances of a writer preset can share a path in the editor until
    // detached. The same in a definition or an executable plan is invalid.
    fn unique_destinations(&self) -> Result<()> {
        if let Some((path, _)) = self.destinations.iter().find(|(_, count)| **count > 1) {
            bail!("multiple writers target {path:?}");
        }
        Ok(())
    }

    fn primitive(
        &mut self,
        path: &str,
        p: &Primitive,
        bindings: &Sources,
        gates: &BTreeSet<usize>,
    ) -> Result<Source> {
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
            (1..=86_400_000).contains(&p.timeout_ms()),
            "timeout_ms must be 1..86400000"
        );
        if let Primitive::Claude(a) | Primitive::Codex(a) | Primitive::Pi(a) = p
            && let Some(model) = &a.model
        {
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
            "expanded workflow exceeds {MAX_STEPS} steps or 8 MiB of instructions"
        );
        let inputs: BTreeMap<_, _> = bindings
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), v.step?)))
            .collect();
        let dependencies = gates.iter().chain(inputs.values()).copied().collect();
        self.steps.push(Step {
            id: path.to_owned(),
            template: crate::template::Template::compile(p)?,
            task: p.clone(),
            inputs,
            dependencies,
        });
        Ok(Source {
            step: Some(index),
            ty: p.output(),
        })
    }
}
