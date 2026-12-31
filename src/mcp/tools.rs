use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};
use weave::model::Workflow;

use super::{
    Control, Options,
    analysis::{self, MAX_DOCUMENT},
    edit, history, proposal, run,
};

/// A domain error is still a successful RPC, with isError and a repair hint.
pub type Reply = Result<Value, Value>;

/// Only omission selects the default. Explicit null must never silently
/// redirect a request. Persist the resolved name just once, in Workspace.
#[derive(Default, Deserialize)]
#[serde(from = "String")]
pub(super) struct FileArg(pub Option<String>);

impl From<String> for FileArg {
    fn from(name: String) -> Self {
        Self(Some(name))
    }
}

pub fn failure(code: &str, message: &str, hint: &str) -> Value {
    json!({"code":code, "message":message, "hint":hint})
}

#[derive(Clone, Copy)]
pub enum Tool {
    Schema,
    Validate,
    Inspect,
    Workflow,
    Create,
    Propose,
    Apply,
    Runs,
    Run,
    PreviewRun,
    PreviewRecovery,
    Execute,
}

impl Tool {
    const ALL: [Self; 12] = [
        Self::Schema,
        Self::Validate,
        Self::Inspect,
        Self::Workflow,
        Self::Create,
        Self::Propose,
        Self::Apply,
        Self::Runs,
        Self::Run,
        Self::PreviewRun,
        Self::PreviewRecovery,
        Self::Execute,
    ];

    pub fn mutating(self, options: &Options) -> bool {
        matches!(
            self,
            Self::Create | Self::Propose | Self::Apply | Self::Execute
        ) || (matches!(self, Self::PreviewRun | Self::PreviewRecovery) && options.allow_run)
    }

    fn enabled(self, options: &Options) -> bool {
        match self {
            Self::Schema | Self::Validate | Self::Inspect => true,
            Self::Runs | Self::Run | Self::PreviewRecovery => options.history,
            Self::Execute => options.allow_run,
            Self::Workflow | Self::PreviewRun => options.workspace() || options.file.is_some(),
            Self::Create | Self::Propose | Self::Apply => options.allow_edit,
        }
    }

    pub fn named(name: &str, options: &Options) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|t| t.name() == name && t.enabled(options))
    }

    fn name(self) -> &'static str {
        match self {
            Self::Schema => "weave_schema",
            Self::Validate => "weave_validate",
            Self::Inspect => "weave_inspect",
            Self::Workflow => "weave_workflow",
            Self::Create => "weave_create",
            Self::Runs => "weave_runs",
            Self::Run => "weave_run",
            Self::PreviewRun => "weave_preview_run",
            Self::PreviewRecovery => "weave_preview_recovery",
            Self::Execute => "weave_execute",
            Self::Propose => "weave_propose",
            Self::Apply => "weave_apply",
        }
    }

    pub fn list(options: &Options) -> Vec<Value> {
        Self::ALL
            .into_iter()
            .filter(|t| t.enabled(options))
            .map(|tool| tool.describe(options))
            .collect()
    }

    fn describe(self, options: &Options) -> Value {
        let document = json!({"type":"string","maxLength":MAX_DOCUMENT,
            "description":"Original UTF-8 workflow JSON text, up to 256 KiB. Preserve duplicate keys."});
        let mut schema = json!({"type":"object","properties":{},"additionalProperties":false});
        if matches!(self, Self::Validate | Self::Inspect | Self::Create) {
            schema["properties"]["document"] = document;
            schema["required"] = json!(["document"]);
        }
        if matches!(self, Self::Inspect | Self::Workflow) {
            schema["properties"]["offset"] =
                json!({"type":"integer","minimum":0,"maximum":256,"default":0});
            schema["properties"]["limit"] =
                json!({"type":"integer","minimum":1,"maximum":64,"default":32});
        }
        let description = match self {
            Self::Schema => "Get the portable Weave v1 JSON Schema. No file access.",
            Self::Validate => {
                "Validate Weave workflow JSON text for editability and complete graph validity. No filesystem preflight or execution."
            }
            Self::Inspect => {
                "Inspect a page of cards and compiled steps, named sources, limits and possible effects. Follow next_offset. Omits instructions and values. No file access or execution."
            }
            Self::Workflow => {
                "Read an existing workflow's base digest and structural view. Follow next_offset. Omits instructions and values. Never runs a task."
            }
            Self::Create => {
                "Propose a new workflow at an unused name from complete v1 JSON text. Missing positions are placed automatically. No file change or execution. After local approval call weave_apply with the one-use proposal within one hour."
            }
            Self::Propose => {
                schema = json!(schemars::schema_for!(edit::Edit));
                "Preview new v1 cards, wires and trigger changes against an exact base. Mention each trigger ID once. Updates replace the whole definition. Stores a one-hour proposal for local review. No file change or listener activation."
            }
            Self::Runs => {
                schema = json!(schemars::schema_for!(history::Runs));
                "List recent run IDs, revisions and status for this selected source and working directory. Newest first."
            }
            Self::Run => {
                schema = json!(schemars::schema_for!(history::Run));
                "Inspect a saved run by run_id. Shows attempts, blocking dependencies, selected arms and named input sources. Omits private values and logs."
            }
            Self::PreviewRun => {
                schema = json!(schemars::schema_for!(run::Start));
                "Preflight an existing workflow at its exact base. With launch authority, store a one-hour proposal for local approval before weave_execute. Never starts work."
            }
            Self::PreviewRecovery => {
                schema = json!(schemars::schema_for!(run::Repair));
                "Preview retry, resume or rollback on a saved revision. Shows steps to execute and retain. With launch authority, store a one-hour proposal. Never starts work."
            }
            Self::Execute => {
                schema = json!(schemars::schema_for!(proposal::Claim));
                "Execute an exact locally approved run or recovery once. Shells and agents can have external effects. Inspect history if the reply is lost."
            }
            Self::Apply => {
                schema = json!(schemars::schema_for!(proposal::Claim));
                "Apply one locally approved creation or edit to the exact proposed file. Recheck weave_workflow on any conflict or missing reply. Never runs tasks."
            }
        };
        if options.workspace()
            && matches!(
                self,
                Self::Workflow
                    | Self::Create
                    | Self::Propose
                    | Self::PreviewRun
                    | Self::Runs
                    | Self::Run
                    | Self::PreviewRecovery
            )
        {
            schema["properties"]["file"] = json!({
                "type":"string", "default":"workflow.json", "maxLength":255,
                "description":"Direct .json name in the server working directory, up to 255 UTF-8 bytes. No leading dot or dash, path separators or controls. Use the same name across calls."
            });
        }
        let read_only = !self.mutating(options);
        json!({"name":self.name(),"description":description,"inputSchema":schema,
            "annotations":{"readOnlyHint":read_only,"openWorldHint":matches!(self,Self::Execute),
                "destructiveHint":matches!(self,Self::Apply|Self::Execute),"idempotentHint":read_only}})
    }

    pub fn call(self, arguments: &RawValue, options: &Options, control: &Control) -> Reply {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Text {
            document: String,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Inspection {
            document: String,
            #[serde(default)]
            offset: usize,
            #[serde(default = "page_size")]
            limit: usize,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Page {
            #[serde(default)]
            file: FileArg,
            #[serde(default)]
            offset: usize,
            #[serde(default = "page_size")]
            limit: usize,
        }
        fn page_size() -> usize {
            32
        }
        let bad_args = || {
            failure(
                "invalid_arguments",
                "Arguments do not match this tool.",
                "Supply document as raw JSON text for weave_validate or weave_inspect. Pages accept offset (0–256) and limit (1–64).",
            )
        };
        let text = arguments.get();
        match self {
            Self::Schema => {
                if serde_json::from_str::<Value>(text).ok() != Some(json!({})) {
                    return Err(failure(
                        "invalid_arguments",
                        "weave_schema takes no arguments.",
                        "Pass an empty object.",
                    ));
                }
                Ok(json!({"schema":schemars::schema_for!(Workflow)}))
            }
            Self::Validate => {
                let args: Text = serde_json::from_str(text).map_err(|_| bad_args())?;
                analysis::analyze(&args.document, None)
            }
            Self::Inspect => {
                let args: Inspection = serde_json::from_str(text).map_err(|_| bad_args())?;
                if args.offset > 256 || !(1..=64).contains(&args.limit) {
                    return Err(bad_args());
                }
                analysis::analyze(&args.document, Some((args.offset, args.limit)))
            }
            Self::Workflow => {
                let args: Page = serde_json::from_str(text).map_err(|_| bad_args())?;
                if args.offset > 256 || !(1..=64).contains(&args.limit) {
                    return Err(bad_args());
                }
                let file = options.select(&args.file)?;
                let view = edit::workflow(&file, (args.offset, args.limit))?;
                Ok(options.identify(&file, view))
            }
            Self::PreviewRun | Self::PreviewRecovery => run::preview(
                arguments,
                options,
                control,
                matches!(self, Self::PreviewRecovery),
            ),
            Self::Execute => run::execute(arguments, options, control),
            Self::Runs => history::list(options, arguments),
            Self::Run => history::show(options, arguments),
            Self::Create => edit::create(options, arguments, control),
            Self::Propose => edit::propose(options, arguments, control),
            Self::Apply => edit::apply(options, arguments, control),
        }
    }
}
