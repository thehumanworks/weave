//! Private one-use proposals. Bind the exact payload to this directory and
//! selected file. No server tool can grant a proposal.
pub(crate) mod operator;
use std::{
    env, fs,
    io::{self, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};

use anyhow::{Context, Result, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use sha2::{Digest, Sha256};
use weave::{approval, document::Document};

use super::{
    Control, Options,
    analysis::MAX_DOCUMENT,
    edit,
    tools::{Reply, failure},
};

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Workspace {
    path: String,
    device: u64,
    inode: u64,
    file: String,
}

impl Workspace {
    fn current(file: &str) -> Result<Self> {
        let cwd = env::current_dir()?;
        let dir = fs::metadata(".")?;
        Ok(Self {
            path: cwd
                .to_str()
                .context("workspace path must be UTF-8")?
                .to_owned(),
            device: dir.dev(),
            inode: dir.ino(),
            file: file.into(),
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    version: u8,
    workspace: Workspace,
    action: Action,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Create {
        request: edit::Create,
        result: String,
    },
    Edit {
        request: edit::Edit,
        result: String,
    },
    Execute(super::run::Intent),
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    /// The exact proposal ID the operator reviewed and approved locally.
    #[schemars(regex(pattern = "^[a-f0-9]{32}$"))]
    proposal: String,
}

pub fn fingerprint(bytes: &[u8]) -> String {
    crate::hex(&Sha256::digest(bytes))
}

pub fn base(document: &Document) -> String {
    fingerprint(document.original_bytes().expect("selected existing file"))
}

pub fn selected(file: &str) -> Result<Document, Value> {
    Document::open_selected(Path::new(file), MAX_DOCUMENT).map_err(|_| {
        failure(
            "file_unavailable",
            "The selected workflow cannot be opened.",
            "Use a regular v1 file here, up to 256 KiB, without links. For a new file, propose its complete text with weave_create if available.",
        )
    })
}

pub fn stale() -> Value {
    failure(
        "stale_base",
        "The selected file changed after the snapshot.",
        "Read weave_workflow again, rebase the additions and request fresh approval.",
    )
}

pub fn unavailable() -> Value {
    failure(
        "proposal_unavailable",
        "The proposal is missing, expired, used, revoked or outside this scope.",
        "Check the selected file and workspace. Inspect the current result before proposing again.",
    )
}

pub fn submit(file: &str, action: Action, control: &Control, mut reply: Value) -> Reply {
    let proposal = Proposal {
        version: 1,
        workspace: Workspace::current(file).map_err(|_| unavailable())?,
        action,
    };
    let bytes = serde_json::to_vec(&proposal).map_err(|_| unavailable())?;
    let id = approval::submit(&bytes,||control.active()).map_err(|_| {
        failure(
            "proposal_limit",
            "Cannot save a pending proposal in private state.",
            "Check the private state directory. Revoke unused proposals locally or wait for the one-hour expiry.",
        )
    })?;
    reply["proposal"] = json!(id);
    reply["hint"] = json!(format!(
        "Ask the operator to review locally with P in the editor or weave approve {id}. Only the operator can grant one use."
    ));
    Ok(reply)
}

pub struct Ticket {
    id: String,
    proposal: Proposal,
    bytes: Vec<u8>,
}

impl Ticket {
    pub fn requested(options: &Options, args: &RawValue) -> Result<Self, Value> {
        let claim: Claim = serde_json::from_str(args.get()).map_err(|_| {
            failure(
                "invalid_arguments",
                "An approved proposal ID is required.",
                "Pass only proposal. Changing an action requires a fresh proposal and approval.",
            )
        })?;
        let ticket = Self::load(&claim.proposal, options.file.as_deref())?;
        // An ID from a wider, explicitly pinned server must not extend
        // this server's authority to names outside its own file policy.
        if !options.permits(ticket.file()) {
            return Err(unavailable());
        }
        Ok(ticket)
    }

    pub fn file(&self) -> &str {
        &self.proposal.workspace.file
    }

    fn load(id: &str, selected_file: Option<&str>) -> Result<Self, Value> {
        let bytes = approval::load(id).map_err(|_| unavailable())?;
        Self::decode(id, bytes, selected_file)
    }

    fn decode(id: &str, bytes: Vec<u8>, selected_file: Option<&str>) -> Result<Self, Value> {
        let proposal: Proposal = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
        let file = selected_file.unwrap_or(&proposal.workspace.file);
        if proposal.version != 1
            || Workspace::current(file).map_err(|_| unavailable())? != proposal.workspace
        {
            return Err(unavailable());
        }
        Ok(Self {
            id: id.into(),
            proposal,
            bytes,
        })
    }

    pub fn action(&self) -> &Action {
        &self.proposal.action
    }

    /// Prepare the exact preview again, including archived recovery evidence.
    /// No approval is read as a consequence of displaying its contents.
    fn describe(&self, out: &mut impl Write, panel: bool) -> Result<()> {
        let file = &self.proposal.workspace.file;
        match self.action() {
            Action::Execute(intent) => intent.review(file, out),
            Action::Create { request, result } => request
                .recheck(file, result)
                .map_err(local)?
                .review(out, panel),
            Action::Edit { request, result } => request
                .recheck(file, result)
                .map_err(local)?
                .review(out, panel),
        }
    }

    pub fn consume(self, control: &Control) -> Result<(), Value> {
        control.check()?;
        approval::consume(&self.id, &self.bytes, ||control.active()).map_err(|_| {
            failure(
                "approval_required",
                "This proposal has no usable approval.",
                "Have the operator review it locally. If a reply was lost, check the current result before proposing again.",
            )
        })?;
        control.check()
    }
}

pub(super) use crate::output::safe_json;

pub fn local(err: Value) -> anyhow::Error {
    anyhow::anyhow!(
        "{} {}",
        err["message"]
            .as_str()
            .unwrap_or("Proposal cannot be verified."),
        err["hint"]
            .as_str()
            .unwrap_or("Check the workflow locally.")
    )
}

pub fn approve(id: &str, yes: bool, revoke: bool) -> Result<()> {
    ensure!(
        id.len() == approval::ID_LEN,
        "expected the 32-character proposal ID"
    );
    if revoke {
        approval::revoke(id)?;
        println!("Revoked {id}.");
        return Ok(());
    }
    let ticket = Ticket::load(id, None).map_err(local)?;
    let workspace = &ticket.proposal.workspace;
    let mut out = io::stdout().lock();
    writeln!(
        out,
        "{} in {}",
        safe_json(&workspace.file)?,
        safe_json(&workspace.path)?
    )?;
    writeln!(out, "ID  {id}")?;
    ticket.describe(&mut out, false)?;
    out.flush()?;
    if yes {
        approval::approve(id, &ticket.bytes, || {
            ensure!(
                Workspace::current(&workspace.file)? == *workspace,
                "workspace changed"
            );
            ticket.describe(&mut io::sink(), false)
        })?;
        writeln!(
            out,
            "Approved once. Revoke before use with\nweave approve {id} --revoke"
        )?;
    } else {
        writeln!(out, "Review only. For 1 use\nweave approve {id} --yes")?;
    }
    Ok(())
}
