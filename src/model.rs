//! The complete file format. No execution state or viewport lives here.
mod decision;
pub use decision::{Arm, Decision, Probability};

use std::{collections::BTreeMap, sync::LazyLock};

use crate::literal::JsonObject;

use anyhow::{Result, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const MAX_PORTS: usize = 32;

fn flow_format_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type":"string","enum":["text","json"],"default":"text"})
}

pub const WORLD_LIMIT: i32 = 1_000_000;
pub(crate) const MAX_COMMAND_BYTES: usize = 96 * 1024;
const COMMAND_PATTERN: &str = r"^\s*[^\s\u0000][^\u0000]*$";

pub type Ports = BTreeMap<String, DataType>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, JsonSchema, Default)]
#[serde(rename_all = "lowercase")]
pub enum DataType {
    #[default]
    Text,
    Json,
    Image,
    Audio,
    Video,
}

impl DataType {
    pub const ALL: [Self; 5] = [
        Self::Text,
        Self::Json,
        Self::Image,
        Self::Audio,
        Self::Video,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Json => "json",
            Self::Image => "image",
            Self::Audio => "audio",
            Self::Video => "video",
        }
    }

    pub fn is_media(self) -> bool {
        matches!(self, Self::Image | Self::Audio | Self::Video)
    }

    fn sink(self) -> &'static Ports {
        static PORTS: LazyLock<BTreeMap<DataType, Ports>> = LazyLock::new(|| {
            DataType::ALL
                .into_iter()
                .map(|ty| (ty, Ports::from([("in".to_owned(), ty)])))
                .collect()
        });
        &PORTS[&self]
    }

    fn is_text(&self) -> bool {
        *self == Self::Text
    }
}

// A type is a JSON string. Derived unit-enum readers also accept objects,
// which would silently rewrite invalid declarations when the UI saves.
impl<'de> Deserialize<'de> for DataType {
    fn deserialize<D: serde::Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        let name = String::deserialize(reader)?;
        Self::ALL
            .into_iter()
            .find(|ty| ty.name() == name)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown port type {name:?}")))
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
        /// Decision arms are named outputs. Other nodes expose one "out".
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loops: Vec<Repeat>,
    /// Optional entry points. Opening, editing and saving never arms them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 16))]
    pub triggers: Vec<crate::trigger::Trigger>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub definitions: BTreeMap<String, Definition>,
});

/// A counted region includes both endpoints. Only the last End can feed
/// downstream nodes. Optional feedback names a declared input on Start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Repeat {
    #[schemars(regex(pattern = r"^[a-zA-Z_][a-zA-Z0-9_-]{0,63}$"))]
    pub start: String,
    #[schemars(regex(pattern = r"^[a-zA-Z_][a-zA-Z0-9_-]{0,63}$"))]
    pub end: String,
    /// Extra passes after the initial pass.
    #[schemars(range(max = 255))]
    pub repeats: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(regex(pattern = r"^[a-zA-Z_][a-zA-Z0-9_-]{0,63}\.[a-zA-Z_][a-zA-Z0-9_-]{0,63}$"))]
    pub feedback: Option<String>,
}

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
            loops: Vec::new(),
            triggers: Vec::new(),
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
            && self.loops == other.loops
            && self.triggers == other.triggers
            && self
                .nodes
                .iter()
                .map(|n| (&n.id, &n.task, n.max_steps))
                .eq(other.nodes.iter().map(|n| (&n.id, &n.task, n.max_steps)))
    }

    pub fn primitive<'a>(&'a self, task: &'a Task) -> Option<&'a Primitive> {
        match task {
            Task::Primitive(p) => Some(p),
            Task::Use { name } => match self.definitions.get(name)? {
                Definition::Preset(p) => Some(p),
                Definition::Graph(_) => None,
            },
        }
    }

    pub fn output_names<'a>(&'a self, task: &'a Task) -> Vec<&'a str> {
        match self.primitive(task) {
            Some(Primitive::Decision(d)) => d.output_names(),
            _ => vec!["out"],
        }
    }

    pub fn feedback(&self, edge: &Edge) -> bool {
        edge.to
            .strip_suffix(".again")
            .and_then(|id| self.node(id))
            .is_some_and(|n| matches!(self.primitive(&n.task), Some(Primitive::Loop { .. })))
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
    /// Committed starts of this primitive in one run, including retries and all rounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1))]
    pub max_steps: Option<u32>,
    /// Canvas cells. Missing coordinates are placed when the editor opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Position>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    /// node.out, decision.arm, or input.port inside a subgraph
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Primitive {
    Shell(Shell),
    #[schemars(transform = without_service_tier)]
    Claude(Agent),
    Codex(Agent),
    #[schemars(transform = without_service_tier)]
    Pi(Agent),
    // The nested mode tag is a oneOf. The outer kind and chosen mode
    // together account for all legal fields in Draft 2020-12.
    #[schemars(extend("unevaluatedProperties" = false))]
    Decision(Decision),
    /// Collect only selected text or JSON inputs into a JSON object keyed by port.
    Join {
        inputs: Ports,
    },
    /// First pass reads seed. Later passes read the preceding decision's feedback.
    Loop {
        #[serde(default, skip_serializing_if = "DataType::is_text")]
        #[schemars(schema_with = "flow_format_schema")]
        format: DataType,
        #[schemars(range(min = 1, max = 256))]
        max_iterations: u32,
    },
    /// Literal text. Braces and whitespace are data.
    TextInput {
        value: String,
    },
    /// An inline object, including nested arrays and exact JSON numbers.
    JsonInput {
        #[schemars(with = "serde_json::Map<String, serde_json::Value>")]
        value: JsonObject,
    },
    /// Read a regular file at execution time.
    FileInput(FileInput),
    /// Publish the incoming text as a result, optionally also writing a file.
    TextOutput(ResultOutput),
    /// Publish the incoming JSON as a result, optionally also writing a file.
    JsonOutput(ResultOutput),
    /// Atomically write a file in the declared format.
    FileOutput(FileOutput),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileInput {
    #[schemars(length(min = 1))]
    pub path: String,
    #[serde(default, skip_serializing_if = "DataType::is_text")]
    #[schemars(extend("default" = DataType::default()))]
    pub format: DataType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 86400000))]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResultOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1))]
    pub path: Option<String>,
    /// Replace an existing regular file at the configured path.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub overwrite: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 86400000))]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = MAX_COMMAND_BYTES))]
    #[schemars(regex(pattern = COMMAND_PATTERN))]
    pub compensate: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileOutput {
    #[schemars(length(min = 1))]
    pub path: String,
    #[serde(default, skip_serializing_if = "DataType::is_text")]
    #[schemars(extend("default" = DataType::default()))]
    pub format: DataType,
    /// Replace an existing regular file at the configured path.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub overwrite: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 86400000))]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = MAX_COMMAND_BYTES))]
    #[schemars(regex(pattern = COMMAND_PATTERN))]
    pub compensate: Option<String>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ServiceTier {
    Standard,
    Fast,
}

impl ServiceTier {
    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::Fast => "Fast",
        }
    }
}

fn without_service_tier(schema: &mut schemars::Schema) {
    if let Some(properties) = schema
        .get_mut("properties")
        .and_then(serde_json::Value::as_object_mut)
    {
        properties.remove("service_tier");
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    /// Instruction sent with the named inputs to a fresh non-interactive session.
    pub prompt: String,
    /// An example JSON object. Every field becomes required, recursively.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<serde_json::Map<String, serde_json::Value>>")]
    pub output_example: Option<JsonObject>,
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
    /// Reasoning effort. Omit or use "default" to inherit the CLI configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = "default"))]
    pub effort: Option<String>,
    /// Codex only. Omit to inherit the CLI configuration for the selected model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<ServiceTier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 86400000))]
    pub timeout_ms: Option<u64>,
}

impl Primitive {
    /// Processes can add named ports. Native nodes have fixed ports.
    pub fn is_process(&self) -> bool {
        matches!(
            self,
            Self::Shell(_) | Self::Claude(_) | Self::Codex(_) | Self::Pi(_)
        )
    }

    pub fn is_result(&self) -> bool {
        matches!(self, Self::TextOutput(_) | Self::JsonOutput(_))
    }

    pub fn is_writer(&self) -> bool {
        self.is_result() || matches!(self, Self::FileOutput(_))
    }

    pub fn destination(&self) -> Option<&str> {
        match self {
            Self::TextOutput(t) | Self::JsonOutput(t) => t.path.as_deref(),
            Self::FileOutput(t) => Some(&t.path),
            _ => None,
        }
    }

    pub fn overwrite(&self) -> bool {
        match self {
            Self::TextOutput(t) | Self::JsonOutput(t) => t.overwrite,
            Self::FileOutput(t) => t.overwrite,
            _ => false,
        }
    }

    pub fn is_template(&self) -> bool {
        match self {
            Self::Shell(s) => s.template,
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => a.template,
            _ => false,
        }
    }

    /// The local name is the receiving port, even after a rewire or a rename.
    pub fn reference(port: &str) -> String {
        format!("{{{{{port}.out}}}}")
    }

    /// Editing an instruction is the only implicit opt-in. Simply opening an old
    /// command containing literal braces must not change how it executes.
    pub fn edit_instruction(&mut self, value: &str, inserted: bool) {
        if value == self.instruction() && !inserted {
            return;
        }
        let template = crate::template::enabled_on_edit(self, value, inserted);
        match self {
            Self::Shell(s) => {
                s.command = value.to_owned();
                s.template = template;
            }
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => {
                a.prompt = value.to_owned();
                a.template = template;
            }
            _ => (),
        }
    }

    pub fn agent(&self) -> Option<&Agent> {
        match self {
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => Some(a),
            _ => None,
        }
    }

    pub fn effort(&self) -> Option<&str> {
        self.agent()?.effort.as_deref().filter(|&s| s != "default")
    }

    pub fn supports_service_tier(&self) -> bool {
        let Self::Codex(agent) = self else {
            return false;
        };
        // Codex 0.180: `codex debug models --bundled`, additional_speed_tiers
        // containing "fast". Keep validation offline and identical across hosts.
        matches!(
            agent.model.as_deref(),
            Some(
                "gpt-6.3-astra"
                    | "gpt-6.2-sol"
                    | "gpt-6.2-astra"
                    | "gpt-6.1-sol"
                    | "gpt-6.1-terra"
                    | "gpt-6-astra"
                    | "gpt-6-sol"
                    | "gpt-6-luna"
                    | "gpt-5.6-sol"
                    | "gpt-5.6-terra"
                    | "gpt-5.6-luna"
                    | "gpt-5.5"
                    | "codex-auto-review"
            )
        )
    }

    pub fn effort_levels(&self) -> &'static [&'static str] {
        match self {
            Self::Claude(_) => &["low", "medium", "high", "xhigh", "max"],
            Self::Pi(_) => &["off", "minimal", "low", "medium", "high", "xhigh", "max"],
            Self::Codex(_) => &[
                "none",
                "minimal",
                "low",
                "medium",
                "high",
                "xhigh",
                "max",
                "ultra",
                "persistent",
            ],
            _ => &[],
        }
    }

    pub fn model(&self) -> Option<&str> {
        self.agent()?.model.as_deref()
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Shell(_) => "shell",
            Self::Claude(_) => "claude",
            Self::Codex(_) => "codex",
            Self::Pi(_) => "pi",
            Self::Decision(_) => "decision",
            Self::Loop { .. } => "loop",
            Self::Join { .. } => "join",
            Self::TextInput { .. } => "text_input",
            Self::JsonInput { .. } => "json_input",
            Self::FileInput(_) => "file_input",
            Self::TextOutput(_) => "text_output",
            Self::JsonOutput(_) => "json_output",
            Self::FileOutput(_) => "file_output",
        }
    }

    pub fn inputs(&self) -> &Ports {
        static EMPTY: Ports = Ports::new();
        match self {
            Self::Shell(s) => &s.inputs,
            Self::Join { inputs } => inputs,
            Self::Loop { format, .. } => {
                static PORTS: LazyLock<BTreeMap<DataType, Ports>> = LazyLock::new(|| {
                    DataType::ALL
                        .into_iter()
                        .map(|ty| (ty, Ports::from([("seed".into(), ty), ("again".into(), ty)])))
                        .collect()
                });
                &PORTS[format]
            }
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => &a.inputs,
            Self::TextInput { .. } | Self::JsonInput { .. } | Self::FileInput(_) => &EMPTY,
            _ => self.output().sink(),
        }
    }

    pub fn inputs_mut(&mut self) -> Option<&mut Ports> {
        match self {
            Self::Shell(s) => Some(&mut s.inputs),
            Self::Join { inputs } => Some(inputs),
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => Some(&mut a.inputs),
            _ => None,
        }
    }

    pub fn output(&self) -> DataType {
        match self {
            Self::Shell(s) => s.output,
            Self::Decision(d) => d.format(),
            Self::Join { .. } => DataType::Json,
            Self::Loop { format, .. } => *format,
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) if a.output_example.is_some() => {
                DataType::Json
            }
            Self::JsonInput { .. } | Self::JsonOutput(_) => DataType::Json,
            Self::FileInput(f) => f.format,
            Self::FileOutput(f) => f.format,
            _ => DataType::Text,
        }
    }

    pub fn set_timeout_ms(&mut self, timeout: Option<u64>) {
        match self {
            Self::Shell(s) => s.timeout_ms = timeout,
            Self::Decision(Decision::Model { timeout_ms, .. }) => *timeout_ms = timeout,
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => a.timeout_ms = timeout,
            Self::FileInput(f) => f.timeout_ms = timeout,
            Self::FileOutput(f) => f.timeout_ms = timeout,
            Self::TextOutput(t) | Self::JsonOutput(t) => t.timeout_ms = timeout,
            _ => (),
        }
    }

    pub fn timeout_ms(&self) -> Option<u64> {
        match self {
            Self::Shell(s) => s.timeout_ms,
            Self::Decision(Decision::Model { timeout_ms, .. }) => *timeout_ms,
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => a.timeout_ms,
            Self::FileInput(f) => f.timeout_ms,
            Self::FileOutput(f) => f.timeout_ms,
            Self::TextOutput(t) | Self::JsonOutput(t) => t.timeout_ms,
            _ => None,
        }
    }

    pub fn instruction(&self) -> &str {
        match self {
            Self::Shell(s) => &s.command,
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => &a.prompt,
            Self::TextInput { value } => value,
            Self::JsonInput { value } => value.as_str(),
            Self::FileInput(f) => &f.path,
            _ => self.destination().unwrap_or(""),
        }
    }

    pub fn compensate(&self) -> Option<&str> {
        match self {
            Self::Shell(s) => s.compensate.as_deref(),
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => a.compensate.as_deref(),
            Self::FileOutput(f) => f.compensate.as_deref(),
            Self::TextOutput(t) | Self::JsonOutput(t) => t.compensate.as_deref(),
            _ => None,
        }
    }

    pub fn compensate_mut(&mut self) -> Option<&mut Option<String>> {
        match self {
            Self::Shell(s) => Some(&mut s.compensate),
            Self::Claude(a) | Self::Codex(a) | Self::Pi(a) => Some(&mut a.compensate),
            Self::FileOutput(f) => Some(&mut f.compensate),
            Self::TextOutput(t) | Self::JsonOutput(t) => Some(&mut t.compensate),
            _ => None,
        }
    }
}
