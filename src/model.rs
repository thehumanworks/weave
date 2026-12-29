//! The complete file format. No execution state or viewport lives here.
use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const WORLD_LIMIT: i32 = 1_000_000;
pub(crate) const MAX_COMMAND_BYTES: usize = 96 * 1024;
const COMMAND_PATTERN: &str = r"^\s*[^\s\u0000][^\u0000]*$";

pub type Ports = BTreeMap<String, DataType>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema, Default)]
#[serde(rename_all = "lowercase")]
pub enum DataType {
    #[default]
    Text,
    Json,
}

impl DataType {
    fn is_text(&self) -> bool {
        *self == Self::Text
    }
}

// A type is a JSON string. Derived unit-enum readers also accept objects,
// which would silently rewrite invalid declarations when the UI saves.
impl<'de> Deserialize<'de> for DataType {
    fn deserialize<D: serde::Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        match String::deserialize(reader)?.as_str() {
            "text" => Ok(Self::Text),
            "json" => Ok(Self::Json),
            other => Err(serde::de::Error::unknown_variant(other, &["text", "json"])),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema, Default)]
#[serde(rename_all = "lowercase")]
pub enum OnFailure {
    #[default]
    Keep,
    Rollback,
}

impl OnFailure {
    fn is_keep(&self) -> bool {
        *self == Self::Keep
    }
}

// As with DataType, an enum object must not silently enable a policy.
impl<'de> Deserialize<'de> for OnFailure {
    fn deserialize<D: serde::Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        match String::deserialize(reader)?.as_str() {
            "keep" => Ok(Self::Keep),
            "rollback" => Ok(Self::Rollback),
            other => Err(serde::de::Error::unknown_variant(
                other,
                &["keep", "rollback"],
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct Position {
    #[schemars(range(min = -1000000, max = 1000000))]
    pub x: i32,
    #[schemars(range(min = -1000000, max = 1000000))]
    pub y: i32,
}

// Keep the derived reader private so every public JSON path goes through
// document::parse. Both derives must see the same fields and attributes.
macro_rules! workflow {
    ($fields:tt) => {
        /// A complete graph. Edges bind a named output to a required input.
        /// Version 1 has one output, named "out", on every node.
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
        #[serde(deny_unknown_fields)]
        pub struct Workflow $fields

        #[derive(Deserialize, JsonSchema)]
        #[serde(remote = "Workflow", deny_unknown_fields)]
        pub(crate) struct WorkflowFields $fields
    };
}

workflow!({
    #[serde(default, rename = "$schema", skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    #[schemars(range(min = 1, max = 1))]
    pub version: u8,
    /// Keep results for retry by default. Rollback runs compensation hooks after failure.
    #[serde(default, skip_serializing_if = "OnFailure::is_keep")]
    #[schemars(extend("default" = OnFailure::default()))]
    pub on_failure: OnFailure,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub definitions: BTreeMap<String, Definition>,
});

impl<'de> Deserialize<'de> for Workflow {
    fn deserialize<D: serde::Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        let raw = Box::<serde_json::value::RawValue>::deserialize(reader)?;
        crate::document::parse(raw.get().as_bytes()).map_err(serde::de::Error::custom)
    }
}

impl Default for Workflow {
    fn default() -> Self {
        Self {
            version: 1,
            on_failure: OnFailure::default(),
            schema: None,
            nodes: Vec::new(),
            edges: Vec::new(),
            definitions: BTreeMap::new(),
        }
    }
}

impl Workflow {
    pub fn check_version(&self) -> Result<()> {
        ensure!(
            self.version == 1,
            "unsupported workflow version {} (expected 1)",
            self.version
        );
        Ok(())
    }

    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|node| node.id == id)
    }

    /// Only a geometry change may keep an editor's validated draft and
    /// live results. Node order matters for selection, never for execution.
    pub fn same_tasks_and_wiring(&self, other: &Self) -> bool {
        self.version == other.version
            && self.on_failure == other.on_failure
            && self.definitions == other.definitions
            && self.edges == other.edges
            && self
                .nodes
                .iter()
                .map(|n| (&n.id, &n.task))
                .eq(other.nodes.iter().map(|n| (&n.id, &n.task)))
    }

    pub fn inputs<'a>(&'a self, task: &'a Task) -> Option<&'a Ports> {
        match task {
            Task::Use { name } => self.definitions.get(name).map(Definition::inputs),
            Task::Primitive(p) => Some(p.inputs()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Node {
    #[schemars(regex(pattern = r"^[a-zA-Z_][a-zA-Z0-9_-]{0,63}$"))]
    pub id: String,
    pub task: Task,
    /// Canvas cells. Missing coordinates are placed when the editor opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Position>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    /// node.out, or input.port inside a subgraph
    pub from: String,
    /// node.port
    pub to: String,
}

impl Edge {
    pub fn new(from: &str, to: &str, port: &str) -> Self {
        Self {
            from: format!("{from}.out"),
            to: format!("{to}.{port}"),
        }
    }

    pub fn touches(&self, id: &str) -> bool {
        [&self.from, &self.to]
            .iter()
            .any(|s| s.split_once('.').is_some_and(|(n, _)| n == id))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub enum Task {
    /// An instance of a named preset or subgraph in definitions.
    Use {
        #[serde(rename = "use")]
        name: String,
    },
    Primitive(Primitive),
}

/// Define a reusable configured primitive, or compose a graph from other nodes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Definition {
    Preset(Primitive),
    Graph(Package),
}

impl Definition {
    pub fn inputs(&self) -> &Ports {
        match self {
            Self::Preset(p) => p.inputs(),
            Self::Graph(g) => &g.inputs,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub inputs: Ports,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// The one node.out that depends on every internal node.
    pub output: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Primitive {
    Shell(Shell),
    Claude(Agent),
    Codex(Agent),
    Pi(Agent),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Shell {
    /// Shell command. A stream template starts with {{port.out}}. Data travels over stdin.
    pub command: String,
    /// Enable leading {{port.out}} stream selection for this command.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[schemars(extend("default" = false))]
    pub template: bool,
    /// Shell command for rollback. Receives this step's successful output on stdin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = MAX_COMMAND_BYTES))]
    #[schemars(regex(pattern = COMMAND_PATTERN))]
    pub compensate: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inputs: Ports,
    #[serde(default, skip_serializing_if = "DataType::is_text")]
    #[schemars(extend("default" = DataType::default()))]
    pub output: DataType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 86400000))]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    /// Instruction sent with the named inputs to a fresh non-interactive session.
    pub prompt: String,
    /// Insert {{port.out}} directly into this prompt. Other inputs follow as JSON.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[schemars(extend("default" = false))]
    pub template: bool,
    /// Shell command for rollback. Receives this step's successful output on stdin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = MAX_COMMAND_BYTES))]
    #[schemars(regex(pattern = COMMAND_PATTERN))]
    pub compensate: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inputs: Ports,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 86400000))]
    pub timeout_ms: Option<u64>,
}

impl Primitive {
    pub fn is_template(&self) -> bool {
        match self {
            Self::Shell(s) => s.template,
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => a.template,
        }
    }

    /// The local name is the receiving port, even after a rewire or a rename.
    pub fn reference(port: &str) -> String {
        format!("{{{{{port}.out}}}}")
    }

    /// Editing an instruction is the only implicit opt-in. Simply opening an old
    /// command containing literal braces must not change how it executes.
    pub fn edit_instruction(&mut self, value: &str) {
        let template = self.is_template() && value.contains("{{")
            || value.split("{{").skip(1).any(|token| {
                token
                    .split_once("}}")
                    .map_or(token, |(key, _)| key)
                    .contains(".out")
            });
        match self {
            Self::Shell(s) => {
                s.command = value.to_owned();
                s.template = template;
            }
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => {
                a.prompt = value.to_owned();
                a.template = template;
            }
        }
    }

    pub fn model(&self) -> Option<&str> {
        match self {
            Self::Shell(_) => None,
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => a.model.as_deref(),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Shell(_) => "shell",
            Self::Claude(_) => "claude",
            Self::Codex(_) => "codex",
            Self::Pi(_) => "pi",
        }
    }

    pub fn inputs(&self) -> &Ports {
        match self {
            Self::Shell(s) => &s.inputs,
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => &a.inputs,
        }
    }

    pub fn inputs_mut(&mut self) -> &mut Ports {
        match self {
            Self::Shell(s) => &mut s.inputs,
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => &mut a.inputs,
        }
    }

    pub fn output(&self) -> DataType {
        match self {
            Self::Shell(s) => s.output,
            _ => DataType::Text,
        }
    }

    pub fn timeout_ms(&self) -> u64 {
        match self {
            Self::Shell(s) => s.timeout_ms,
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => a.timeout_ms,
        }
        .unwrap_or(300_000)
    }

    pub fn instruction(&self) -> &str {
        match self {
            Self::Shell(s) => &s.command,
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => &a.prompt,
        }
    }

    pub fn compensate(&self) -> Option<&str> {
        match self {
            Self::Shell(s) => s.compensate.as_deref(),
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => a.compensate.as_deref(),
        }
    }

    pub fn compensate_mut(&mut self) -> &mut Option<String> {
        match self {
            Self::Shell(s) => &mut s.compensate,
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => &mut a.compensate,
        }
    }
}
