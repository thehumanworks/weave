//! Typed changes to the portable v1 graph. Only missing positions move.
mod triggers;
use std::{io::Write, path::Path};

use super::{
    Control, Options,
    analysis::{self, MAX_DOCUMENT},
    proposal::{self, Action, Ticket, base, fingerprint, safe_json, selected, stale},
    tools::{FileArg, Reply, failure},
};
use anyhow::Result;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use weave::{
    document::{self, Document},
    layout,
    model::{Edge, Node},
    trigger::Trigger,
};

fn empty_array() -> Box<RawValue> {
    RawValue::from_string("[]".into()).expect("empty array")
}

/// Deserialize card and wire arrays through document::parse. This preserves numeric
/// lexemes in literal objects and rejects positional encodings of structs.
#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    file: FileArg,
    /// The base returned by weave_workflow. Whitespace changes count.
    #[schemars(regex(pattern = "^[a-f0-9]{64}$"))]
    base: String,
    /// Additional v1 nodes. Leave position absent for automatic placement.
    #[serde(default = "empty_array")]
    #[schemars(with = "Vec<Node>")]
    add_nodes: Box<RawValue>,
    /// Additional v1 edges. Each input can have one source.
    #[serde(default = "empty_array")]
    #[schemars(with = "Vec<Edge>")]
    connect: Box<RawValue>,
    /// Append new schedule or webhook definitions. An edit never starts a listener.
    #[serde(
        default,
        deserialize_with = "triggers::definitions",
        skip_serializing_if = "Vec::is_empty"
    )]
    #[schemars(with = "Vec<Trigger>", length(max = 16))]
    add_triggers: Vec<Trigger>,
    /// Replace existing definitions in place by ID. Omit input to clear the binding.
    #[serde(
        default,
        deserialize_with = "triggers::definitions",
        skip_serializing_if = "Vec::is_empty"
    )]
    #[schemars(with = "Vec<Trigger>", length(max = 16))]
    update_triggers: Vec<Trigger>,
    /// Existing trigger IDs to remove. The input cards stay in the workflow.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 16))]
    remove_triggers: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Create {
    #[serde(default, skip_serializing)]
    file: FileArg,
    document: String,
}

pub fn workflow(file: &str, page: (usize, usize)) -> Reply {
    let doc = selected(file)?;
    // An editable, incomplete draft is a useful result for the next edit.
    let mut view = match analysis::analyze_workflow(&doc.workflow, Some(page)) {
        Ok(view) => view,
        Err(view) if view["draft"] == true => view,
        Err(view) => return Err(view),
    };
    view["base"] = json!(base(&doc));
    Ok(view)
}

fn bad_edit() -> Value {
    failure(
        "invalid_edit",
        "Expected an exact base and at least one card, wire or trigger change.",
        "Use the weave_workflow base with add_nodes, connect, add_triggers, update_triggers or remove_triggers. Supply v1 objects, or IDs for removals.",
    )
}

pub struct Preview {
    creating: bool,
    doc: Document,
    result: String,
    // File order is preserved. Appended slices give both the semantic diff
    // for the client and the exact data printed for the operator.
    first_node: usize,
    first_edge: usize,
    placed: Vec<usize>,
    triggers: triggers::Changes,
}

impl Preview {
    fn prepare(
        mut doc: Document,
        first_node: usize,
        first_edge: usize,
        triggers: triggers::Changes,
    ) -> Result<Self, Value> {
        let graph = &mut doc.workflow;
        analysis::analyze_workflow(graph, None).map_err(invalid_edit)?;
        let placed = graph
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(i, node)| node.position.is_none().then_some(i))
            .collect();
        layout::place_missing(graph);
        let bytes = document::encode(graph).map_err(|_| too_large())?;
        if bytes.len() > MAX_DOCUMENT {
            return Err(too_large());
        }
        Ok(Self {
            creating: !doc.is_published(),
            doc,
            result: fingerprint(&bytes),
            first_node,
            first_edge,
            placed,
            triggers,
        })
    }

    fn check(self, result: &str) -> Result<Self, Value> {
        if self.result != result {
            return Err(stale());
        }
        Ok(self)
    }

    fn diff(&self) -> Value {
        let graph = &self.doc.workflow;
        let nodes = &graph.nodes[self.first_node..];
        let mut diff = json!({
            "added_nodes": nodes.iter().map(|node| &node.id).collect::<Vec<_>>(),
            "added_edges": &graph.edges[self.first_edge..],
            "placed": self.placed.iter().map(|&i| &graph.nodes[i].id).collect::<Vec<_>>(),
            "positions": self.placed.iter().map(|&i| (&graph.nodes[i].id,graph.nodes[i].position)).collect::<std::collections::BTreeMap<_,_>>(),
        });
        if !self.triggers.is_empty() {
            let Value::Object(fields) = json!(self.triggers) else {
                unreachable!()
            };
            diff.as_object_mut().unwrap().extend(fields);
        }
        if self.creating && !graph.definitions.is_empty() {
            diff["definitions"] = json!(graph.definitions.keys().collect::<Vec<_>>());
        }
        diff
    }

    pub fn review(&self, out: &mut impl Write, panel: bool) -> Result<()> {
        let graph = &self.doc.workflow;
        let additions = &graph.nodes[self.first_node..];
        let edges = &graph.edges[self.first_edge..];
        let count = |n, noun| format!("{n} {noun}{}", if n == 1 { "" } else { "s" });
        let cards = count(additions.len(), "card");
        let wires = count(edges.len(), "wire");
        if self.creating {
            if !panel {
                write!(out, "Create · ")?;
            }
            writeln!(out, "{cards} · {wires}")?;
            writeln!(out, "New file only.\nNo tasks run.")?;
            writeln!(
                out,
                "v{} · on_failure {}",
                graph.version,
                safe_json(&graph.on_failure)?
            )?;
            if let Some(schema) = &graph.schema {
                writeln!(out, "$schema {}", safe_json(schema)?)?;
            }
            for (name, definition) in &graph.definitions {
                writeln!(out, "Definition {name}  {}", safe_json(definition)?)?;
            }
            for region in &graph.loops {
                writeln!(out, "Loop {}", safe_json(region)?)?;
            }
        } else if panel {
            if !self.triggers.is_empty() {
                self.triggers.review(out)?;
            }
            if !additions.is_empty() || !edges.is_empty() {
                writeln!(out, "+{cards} · +{wires}")?;
            }
        } else {
            writeln!(out, "Edit · +{cards} · +{wires}")?;
            writeln!(out, "{} → {}", &base(&self.doc)[..12], &self.result[..12])?;
        }
        for node in additions {
            let pos = node.position.expect("placed card");
            let limit = node
                .max_steps
                .map(|n| format!(" · max_steps {n}"))
                .unwrap_or_default();
            writeln!(out, "+ {} at ({}, {}){limit}", node.id, pos.x, pos.y)?;
            writeln!(out, "  {}", safe_json(&node.task)?)?;
        }
        for &i in self.placed.iter().filter(|&&i| i < self.first_node) {
            let node = &graph.nodes[i];
            let pos = node.position.expect("placed card");
            writeln!(out, "+ Place {} at ({}, {})", node.id, pos.x, pos.y)?;
        }
        for edge in edges {
            writeln!(out, "+ {} → {}", edge.from, edge.to)?;
        }
        if self.creating {
            if !self.triggers.is_empty() {
                self.triggers.review(out)?;
            }
            writeln!(out, "Snapshot {}", self.result)?;
            return Ok(());
        }
        if !graph.triggers.is_empty() || !self.triggers.is_empty() {
            writeln!(
                out,
                "Saving stops further intake when a listener sees the change."
            )?;
        }
        writeln!(out, "Reformats the file.")?;
        if panel {
            writeln!(out, "{} → {}", &base(&self.doc)[..12], &self.result[..12])?;
        } else if !self.triggers.is_empty() {
            self.triggers.review(out)?;
        }
        writeln!(out, "No tasks run.")?;
        Ok(())
    }
}

impl Edit {
    /// Local list hint. Skip literal data and leave compilation, placement
    /// and the full diff to the selected entry.
    pub(super) fn summary(&self) -> Option<String> {
        let count = |raw: &RawValue| {
            serde_json::from_str::<Vec<serde::de::IgnoredAny>>(raw.get())
                .ok()
                .map(|values| values.len())
        };
        let cards = count(&self.add_nodes)?;
        let wires = count(&self.connect)?;
        let triggers =
            self.add_triggers.len() + self.update_triggers.len() + self.remove_triggers.len();
        let total = cards + wires + triggers;
        let unit = match (cards, wires, triggers) {
            (_, 0, 0) => "card",
            (0, _, 0) => "wire",
            (0, 0, _) => "trigger",
            _ => "change",
        };
        Some(format!(
            "{total} {unit}{}",
            if total == 1 { "" } else { "s" }
        ))
    }

    fn prepare(&self, file: &str) -> Result<Preview, Value> {
        let mut doc = selected(file)?;
        if self.base != base(&doc) {
            return Err(stale());
        }
        let graph = format!(
            r#"{{"version":1,"nodes":{},"edges":{}}}"#,
            self.add_nodes.get(),
            self.connect.get(),
        );
        if graph.len() > MAX_DOCUMENT {
            return Err(too_large());
        }
        let patch = document::parse(graph.as_bytes()).map_err(|_| bad_edit())?;
        let graph = &mut doc.workflow;
        let triggers = self.change_triggers(&mut graph.triggers)?;
        if patch.nodes.is_empty() && patch.edges.is_empty() && triggers.is_empty() {
            return Err(bad_edit());
        }
        let first_node = graph.nodes.len();
        let first_edge = graph.edges.len();
        graph.nodes.extend(patch.nodes);
        graph.edges.extend(patch.edges);
        Preview::prepare(doc, first_node, first_edge, triggers)
    }
    pub fn recheck(&self, file: &str, result: &str) -> Result<Preview, Value> {
        self.prepare(file)?.check(result)
    }
}

fn invalid_edit(mut view: Value) -> Value {
    if let Some(problem) = view["diagnostics"][0].as_object() {
        let message = problem["message"].clone();
        let hint = problem["hint"].clone();
        view["code"] = json!("invalid_edit");
        view["message"] = message;
        view["hint"] = hint;
    }
    view
}

impl Create {
    fn prepare(&self, file: &str) -> Result<Preview, Value> {
        let graph = analysis::parse(&self.document).map_err(invalid_edit)?;
        let triggers = triggers::Changes::new_file(&graph.triggers);
        let doc = Document::create_selected(Path::new(file), graph, MAX_DOCUMENT).map_err(|_| {
            failure("file_unavailable", "Cannot create a workflow at this name.",
                "Choose an unused name in the working directory. To extend an existing workflow, use weave_workflow and weave_propose.")
        })?;
        Preview::prepare(doc, 0, 0, triggers)
    }

    pub fn recheck(&self, file: &str, result: &str) -> Result<Preview, Value> {
        self.prepare(file)?.check(result)
    }
}

fn too_large() -> Value {
    failure(
        "document_limit",
        "The edit or saved file would exceed 256 KiB.",
        "Split the change or edit a larger workflow locally.",
    )
}

pub fn create(options: &Options, args: &RawValue, control: &Control) -> Reply {
    let request: Create = serde_json::from_str(args.get()).map_err(|_| {
        failure("invalid_arguments", "Expected a workflow document.",
            "Supply document as complete v1 JSON text and, for workspace access, an optional file name.")
    })?;
    let file = options.select(&request.file)?;
    let preview = request.prepare(&file)?;
    let reply = json!({
        "valid":true, "preflight":"not_checked",
        "diff":preview.diff(), "result":preview.result,
    });
    proposal::submit(
        &file,
        Action::Create {
            request,
            result: preview.result,
        },
        control,
        options.identify(&file, reply),
    )
}

pub fn propose(options: &Options, args: &RawValue, control: &Control) -> Reply {
    let request: Edit = serde_json::from_str(args.get()).map_err(|_| bad_edit())?;
    let file = options.select(&request.file)?;
    let preview = request.prepare(&file)?;
    let reply = json!({
        "base":request.base, "valid":true, "preflight":"not_checked",
        "diff":preview.diff(), "result":preview.result,
    });
    proposal::submit(
        &file,
        Action::Edit {
            request,
            result: preview.result,
        },
        control,
        options.identify(&file, reply),
    )
}

pub fn apply(options: &Options, args: &RawValue, control: &Control) -> Reply {
    let ticket = Ticket::requested(options, args)?;
    let file = ticket.file().to_owned();
    let mut preview = match ticket.action() {
        Action::Create { request, result } => request.recheck(&file, result)?,
        Action::Edit { request, result } => request.recheck(&file, result)?,
        Action::Execute(_) => return Err(proposal::unavailable()),
    };
    ticket.consume(control)?;
    if preview.doc.save_if(|| control.active()).is_err() {
        if preview.doc.is_published() && base(&preview.doc) == preview.result {
            return Err(failure(
                "uncertain_save",
                "The file was published but its directory flush failed.",
                "Check the file and storage before taking further action. This approval was spent.",
            ));
        }
        if preview.doc.is_published()
            && selected(&file).is_ok_and(|current| base(&current) != base(&preview.doc))
        {
            return Err(stale());
        }
        return Err(failure(
            "save_failed",
            "The edit could not be saved.",
            "Check for a busy editor, changed file or storage failure. Read the workflow again before requesting fresh approval.",
        ));
    }
    Ok(options.identify(
        &file,
        json!({"applied":true,"base":preview.result,"diff":preview.diff()}),
    ))
}
