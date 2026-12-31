//! Supplied text only. This module has no path, journal or launch authority.
use serde_json::{Value, json};
use weave::{
    document,
    model::{MAX_PORTS, Task, Workflow},
    plan::{Draft, Issue, MAX_STEPS, NodeSite, Plan},
};

use super::tools::{Reply, failure};

pub const MAX_DOCUMENT: usize = 256 * 1024;
const MAX_DIAGNOSTICS: usize = 32;

pub fn analyze(text: &str, page: Option<(usize, usize)>) -> Reply {
    analyze_workflow(&parse(text)?, page)
}

pub(super) fn parse(text: &str) -> Result<Workflow, Value> {
    if text.len() > MAX_DOCUMENT {
        return Err(failure(
            "document_limit",
            "Document exceeds 256 KiB.",
            "Send a smaller document or validate the file with the local CLI.",
        ));
    }
    document::parse(text.as_bytes()).map_err(|err| invalid(false, vec![parse_error(text, &err)]))
}

pub fn analyze_workflow(workflow: &Workflow, page: Option<(usize, usize)>) -> Reply {
    let draft = workflow
        .draft()
        .map_err(|e| invalid(false, vec![issue(&e)]))?;
    let mut view = json!({
        "draft":true, "valid":true, "preflight":"not_checked", "diagnostics":[],
        "node_count":workflow.nodes.len(),
    });
    if let Some((offset, limit)) = page {
        graph(&mut view, workflow, &draft, offset, limit);
    }
    match workflow.validate() {
        Ok(plan) => {
            view["step_count"] = json!(plan.len());
            if let Some((offset, limit)) = page {
                expanded(&mut view, &plan, offset, limit);
            }
            Ok(view)
        }
        Err(err) => {
            view["valid"] = json!(false);
            let missing = &draft.missing;
            if !missing.is_empty() {
                view["diagnostics"] = Value::Array(missing.iter().take(MAX_DIAGNOSTICS).map(|p| {
                    let Some((node,port)) = p.split_once('.') else {
                        return json!({"code":"empty_join","node":p.split(' ').next(),
                            "message":"Join needs an input.","hint":"Add and wire at least one named text or JSON input."});
                    };
                    json!({
                        "code":"missing_input", "node":node, "port":port,
                        "message":format!("Unconnected input {p}."),
                        "hint":"Wire one compatible output to this input. A Join needs at least one named input."
                    })
                }).collect());
                view["missing_count"] = json!(missing.len());
            } else if workflow.nodes.is_empty() {
                view["diagnostics"] = json!([failure(
                    "empty_graph",
                    "The graph is empty.",
                    "Add a node such as a text_input."
                )]);
            } else {
                view["diagnostics"] = json!([issue(&err)]);
            }
            Err(view)
        }
    }
}

fn invalid(draft: bool, diagnostics: Vec<Value>) -> Value {
    json!({"draft":draft,"valid":false,"preflight":"not_checked","diagnostics":diagnostics})
}

fn parse_error(text: &str, err: &anyhow::Error) -> Value {
    let Some(source) = err.downcast_ref::<serde_json::Error>() else {
        return failure(
            "invalid_document",
            "Expected a version 1 JSON object.",
            "Use weave_schema and include version, nodes and edges.",
        );
    };
    // Never return Serde's raw error. It can contain literal values or keys.
    let mut result = if source.to_string().starts_with("duplicate key ") {
        failure(
            "duplicate_key",
            "Duplicate key in a JSON object.",
            "Keep each property once, including inside literal values.",
        )
    } else {
        failure(
            "invalid_json",
            "The document does not match the version 1 JSON format.",
            "Check the JSON syntax, required fields and types with weave_schema.",
        )
    };
    // Typed fields use nested RawValue readers. Only the whole-document
    // scanner has document-relative coordinates, including inside literals.
    if let Err(error) = document::check_json(text)
        && let Some(at) = error.downcast_ref::<serde_json::Error>()
        && at.line() != 0
    {
        result["line"] = json!(at.line());
        result["column"] = json!(at.column());
    }
    result
}

fn issue(err: &anyhow::Error) -> Value {
    if let Some(problem) = err.downcast_ref::<weave::trigger::Problem>() {
        return json!({"code":"invalid_trigger","trigger_index":problem.index,
            "field":problem.field,"hint":problem.hint,
            "message":format!("Invalid trigger {}.",problem.index+1)});
    }
    let Some(problem) = err.downcast_ref::<Issue>() else {
        if let Some(NodeSite(node)) = err.downcast_ref::<NodeSite>() {
            return json!({"node":node, "code":"invalid_task",
                "message":format!("Invalid task at {node}."),
                "hint":"Check the instruction, inputs, limits and task settings with weave_schema."});
        }
        return failure(
            "invalid_graph",
            "The workflow violates a graph or task constraint.",
            "Check identifiers, definitions, task settings, loop limits and writer destinations. Use weave validate locally for details.",
        );
    };
    let (node, port) = problem.location();
    let (code, message, hint) = match problem {
        Issue::ReservedInput => (
            "reserved_node",
            "Reserved node name",
            "Rename this node to a free ID such as message and update its wires. input is reserved for package inputs.",
        ),
        Issue::PlanLimit => (
            "plan_limit",
            "The expanded workflow exceeds 256 steps or 8 MiB of instructions.",
            "Reduce loop passes, package instances or instruction sizes.",
        ),
        Issue::UnknownSource(_) => (
            "unknown_source",
            "Unknown source",
            "Connect from an existing node ID.",
        ),
        Issue::UnknownDefinition(_) => (
            "unknown_definition",
            "Missing definition",
            "Reference an existing preset or package with use.",
        ),
        Issue::InvalidLimit(_) => (
            "invalid_limit",
            "Invalid max_steps",
            "Set a positive step limit or remove max_steps.",
        ),
        Issue::UnknownInput(_) => (
            "unknown_input",
            "Unknown input",
            "Use an input declared by the destination task.",
        ),
        Issue::UnknownOutput(_) => (
            "unknown_output",
            "Unknown output",
            "Use out, or the named arm of a Decision.",
        ),
        Issue::UnknownDestination(_) => (
            "unknown_destination",
            "Unknown destination",
            "Connect to an existing node ID and input.",
        ),
        Issue::MultipleSources(_) => (
            "multiple_sources",
            "Multiple sources",
            "Keep one wire per input. Use separate named inputs to combine values.",
        ),
        Issue::Incompatible { .. } => (
            "incompatible_type",
            "Incompatible types",
            "Match the output and input types or add a conversion step.",
        ),
        Issue::Cycle(_) => (
            "cycle",
            "Dependency cycle",
            "Remove the backward wire or use a bounded Loop.",
        ),
        Issue::Duplicate(_) => (
            "duplicate_node",
            "Duplicate node",
            "Choose a unique node ID and update its wires.",
        ),
    };
    let mut diagnostic = failure(code, message, hint);
    if let Some(n) = node {
        diagnostic["node"] = json!(n);
        let target = port
            .map(|p| format!("{n}.{p}"))
            .unwrap_or_else(|| n.to_owned());
        diagnostic["message"] = json!(format!("{message} at {target}."));
    }
    if let Some(p) = port {
        diagnostic["port"] = json!(p);
    }
    if let Issue::Incompatible {
        actual, expected, ..
    } = problem
    {
        diagnostic["actual"] = json!(actual);
        diagnostic["expected"] = json!(expected);
        diagnostic["hint"] = json!(format!(
            "Connect a {} output or convert {} to {} first.",
            expected.name(),
            actual.name(),
            expected.name()
        ));
    }
    diagnostic
}

fn graph(view: &mut Value, workflow: &Workflow, draft: &Draft, offset: usize, limit: usize) {
    view["triggers"] = json!(workflow.triggers);
    view["nodes"] = Value::Array(
        workflow
            .nodes
            .iter()
            .skip(offset)
            .take(limit)
            .map(|node| {
                let mut card = json!({
                    "id":node.id,"position":node.position,"max_steps":node.max_steps,
                    "inputs": workflow.inputs(&node.task),
                    "outputs":workflow.output_names(&node.task),
                    "output_type":draft.outputs[&node.id],
                    "incoming":workflow.edges.iter().filter(|edge|
                        edge.to.split_once('.').is_some_and(|(to,_)| to==node.id)
                    ).collect::<Vec<_>>(),
                });
                if let Task::Use { name } = &node.task {
                    card["definition"] = json!(name);
                }
                card["kind"] = json!(
                    workflow
                        .primitive(&node.task)
                        .map_or("package", |p| p.kind())
                );
                card
            })
            .collect(),
    );
    view["limits"] = json!({"expanded_steps":MAX_STEPS,"input_ports":MAX_PORTS});
    view["loops"] = json!(workflow.loops);
    view["on_failure"] = json!(workflow.on_failure);
    if offset + limit < workflow.nodes.len() {
        view["next_offset"] = json!(offset + limit);
    }
}

fn expanded(view: &mut Value, plan: &Plan, offset: usize, limit: usize) {
    view["steps"] = Value::Array(plan.describe_steps(offset, limit));
    view["outputs"] = json!(plan.outputs().collect::<std::collections::BTreeMap<_, _>>());
    if offset + limit < plan.len() {
        view["next_offset"] = json!(offset + limit);
    }
}
