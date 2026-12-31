//! Admit one foreground delivery into the usual recovery journal.
//! Neither a reply nor a process lifetime owns a receipt. Forget removes
//! detailed provenance and the effective snapshot, leaving just the key,
//! body fingerprint, scope and original run ID to suppress redelivery.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use super::{Journal, RunScope, Saved, Snapshot, Status, Summary, drive, local::Local};
use crate::{
    literal::JsonObject,
    model::{Primitive, Task, Workflow},
    plan::identifier,
    trigger::{
        Trigger,
        schedule::{Schedule, utc_label},
    },
};

const MAX_RECEIPTS: usize = 100_000;
pub const MAX_BODY: usize = 64 * 1024;

// Created lazily under the journal writer. An older v1 journal remains
// readable without migrations, including through read-only MCP sessions.
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS trigger_receipts (
    key BLOB PRIMARY KEY, source BLOB NOT NULL, body BLOB NOT NULL,
    run_id TEXT UNIQUE NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS trigger_source ON trigger_receipts(source);
CREATE INDEX IF NOT EXISTS trigger_occupied ON runs(source,cwd,identity)
    WHERE status IN ('running','rolling_back','interrupted','rollback_interrupted');
CREATE TABLE IF NOT EXISTS trigger_origins (
    run_id TEXT PRIMARY KEY REFERENCES runs ON DELETE CASCADE,
    origin TEXT NOT NULL CHECK(length(origin)<=1024),
    sample BLOB CHECK(sample IS NULL OR length(sample)=32)
) STRICT;
";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Schedule,
    Webhook,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    pub id: String,
    pub kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unix_minute: Option<i64>,
    /// The operator explicitly repeated the saved event in another run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replay_of: Option<String>,
}

impl Origin {
    pub fn label(&self) -> String {
        let label = match self.unix_minute {
            Some(m) => format!("Schedule {} · {}", self.id, utc_label(m)),
            None => format!("Webhook {}", self.id),
        };
        match &self.replay_of {
            Some(id) => format!("{label} · replay of {id}"),
            None => label,
        }
    }
}

pub(super) fn supported(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='trigger_receipts')",
        [],
        |r| r.get(0),
    )
}

pub(super) fn origins(conn: &Connection, infos: &mut [Summary]) -> Result<()> {
    if infos.is_empty() || !supported(conn)? {
        return Ok(());
    }
    let mut stmt = conn.prepare("SELECT origin, sample FROM trigger_origins WHERE run_id=?1")?;
    for info in infos {
        let Some((text, sample)) = stmt
            .query_row([&info.run_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<[u8; 32]>>(1)?))
            })
            .optional()?
        else {
            continue;
        };
        let origin: Origin = serde_json::from_str(&text)?;
        identifier(&origin.id)?;
        if let Some(name) = &origin.input {
            identifier(name)?;
        }
        ensure!(
            origin.input.is_some() == sample.is_some()
                && (origin.kind == Kind::Schedule) == origin.unix_minute.is_some()
                && origin.replay_of.as_deref().is_none_or(valid_run_id),
            "invalid trigger origin"
        );
        info.trigger = Some(origin);
        info.sample = sample;
    }
    Ok(())
}

/// A server can only supply a time slot or an opaque JSON object. Never
/// interpret transport metadata as configuration, paths or shell fragments.
pub struct Delivery(Payload);
enum Payload {
    Schedule(i64),
    Webhook {
        id: String,
        body: JsonObject,
        hash: [u8; 32],
    },
}

impl Delivery {
    pub fn webhook(id: &str, bytes: &[u8]) -> Result<Self> {
        ensure!(
            (1..=128).contains(&id.len())
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b)),
            "invalid delivery ID"
        );
        ensure!(bytes.len() <= MAX_BODY, "event exceeds 64 KiB");
        let body = serde_json::from_slice(bytes)
            .map_err(|_| anyhow::anyhow!("expected a JSON object with unique keys"))?;
        Ok(Self(Payload::Webhook {
            id: id.into(),
            body,
            hash: Sha256::digest(bytes).into(),
        }))
    }

    pub fn schedule(minute: i64) -> Self {
        Self(Payload::Schedule(minute))
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Event<'a> {
    Schedule {
        trigger: &'a str,
        scheduled_at: String,
        unix_minute: i64,
    },
    Webhook {
        trigger: &'a str,
        delivery_id: &'a str,
        body: &'a JsonObject,
    },
}

fn literal<'a>(workflow: &'a Workflow, input: &str) -> Option<&'a JsonObject> {
    match &workflow.node(input)?.task {
        Task::Primitive(Primitive::JsonInput { value }) => Some(value),
        _ => None,
    }
}

fn replace(workflow: &mut Workflow, input: &str, event: JsonObject) -> Option<[u8; 32]> {
    let node = workflow.nodes.iter_mut().find(|n| n.id == input)?;
    let Task::Primitive(Primitive::JsonInput { value }) = &mut node.task else {
        return None;
    };
    let sample = Sha256::digest(value.as_str()).into();
    *value = event;
    Some(sample)
}

pub(super) fn matches(saved: &Saved, graph: &Workflow) -> bool {
    // Events replace exactly one sample. Accept the effective export, or
    // rebuild it from the exact original literal. Never excuse changes to a
    // different card, or to the sample itself, as an event substitution.
    let same = |workflow: &Workflow| workflow.compile_plan().as_ref().ok() == Some(&saved.plan);
    let Some(origin) = &saved.info.trigger else {
        return same(graph);
    };
    let selected = |t: &&Trigger| t.id() == origin.id;
    if saved.workflow.triggers.iter().find(selected) != graph.triggers.iter().find(selected) {
        return false;
    }
    let Some(input) = origin.input.as_deref() else {
        return same(graph);
    };
    let Some(event) = literal(&saved.workflow, input) else {
        return false;
    };
    if literal(graph, input) == Some(event) {
        return same(graph);
    }
    let mut candidate = graph.clone();
    replace(&mut candidate, input, event.clone()) == saved.info.sample && same(&candidate)
}

pub(super) fn valid_run_id(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Use origin rows, not delivery receipts. A manual replay has its own
/// origin and can outlive the run that first received the event.
pub(super) fn busy(
    conn: &Connection,
    (cwd, identity, source): (&Path, &str, &Path),
    except: &str,
) -> Result<Option<String>> {
    let run = conn
        .query_row(
            "SELECT run_id FROM runs JOIN trigger_origins USING(run_id)
         WHERE source=?1 AND cwd=?2 AND identity=?3 AND run_id<>?4
         AND status IN ('running','rolling_back','interrupted','rollback_interrupted')
         LIMIT 1",
            params![
                source.to_str().context("expected UTF-8 source")?,
                cwd.to_str().context("expected UTF-8 cwd")?,
                identity,
                except
            ],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    ensure!(
        run.as_deref().is_none_or(valid_run_id),
        "invalid trigger run"
    );
    Ok(run)
}

fn check_room(conn: &Connection, info: &Summary) -> Result<()> {
    if let Some(other) = busy(
        conn,
        (&info.cwd, &info.identity, &info.source),
        &info.run_id,
    )? {
        anyhow::bail!("trigger busy · inspect run {other} before continuing")
    }
    Ok(())
}

/// A writer must acquire the source again on the first transition out
/// of a settled state. Never impede the current owner's outcome commits.
pub(super) fn check_reentry(conn: &Connection, previous: &Summary, next: Status) -> Result<()> {
    let occupied = |s| {
        matches!(
            s,
            Status::Running
                | Status::RollingBack
                | Status::Interrupted
                | Status::RollbackInterrupted
        )
    };
    if previous.trigger.is_some() && !occupied(previous.status) && occupied(next) {
        check_room(conn, previous)?;
    }
    Ok(())
}

fn save_origin(
    conn: &Connection,
    info: &mut Summary,
    origin: Origin,
    sample: Option<[u8; 32]>,
) -> Result<()> {
    conn.execute(
        "INSERT INTO trigger_origins(run_id, origin, sample) VALUES (?1, ?2, ?3)",
        params![info.run_id, serde_json::to_string(&origin)?, sample],
    )?;
    info.trigger = Some(origin);
    info.sample = sample;
    Ok(())
}

pub(super) fn replay(tx: &Connection, parent: &Summary, info: &mut Summary) -> Result<()> {
    if let Some(mut origin) = parent.trigger.clone() {
        ensure!(
            info.cwd == parent.cwd
                && info.identity == parent.identity
                && info.source == parent.source,
            "replay requires the original workspace and workflow"
        );
        check_room(tx, info)?;
        origin.replay_of = Some(parent.run_id.clone());
        save_origin(tx, info, origin, parent.sample)?;
    }
    Ok(())
}

struct Receipt<'a> {
    scope: &'a RunScope,
    key: [u8; 32],
    source: [u8; 32],
    body: [u8; 32],
}

fn hash(value: impl Serialize) -> Result<[u8; 32]> {
    Ok(Sha256::digest(serde_json::to_vec(&value)?).into())
}

impl Receipt<'_> {
    fn lookup(&self, conn: &Connection) -> Result<Option<Refused>> {
        if !supported(conn)? {
            return Ok(None);
        }
        if let Some((run, hash)) = conn
            .query_row(
                "SELECT run_id, body FROM trigger_receipts WHERE key=?1",
                [self.key],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, [u8; 32]>(1)?)),
            )
            .optional()?
        {
            ensure!(valid_run_id(&run), "invalid receipt");
            return Ok(Some(if hash == self.body {
                Refused::Existing(run)
            } else {
                Refused::Conflict
            }));
        }
        if busy(conn, self.scope.context(), "")?.is_some() {
            return Ok(Some(Refused::Busy));
        }
        let count: usize = conn.query_row(
            "SELECT count(*) FROM trigger_receipts WHERE source=?1",
            [self.source],
            |r| r.get(0),
        )?;
        Ok((count >= MAX_RECEIPTS).then_some(Refused::Full))
    }

    fn store(
        &self,
        tx: &Connection,
        info: &mut Summary,
        origin: Origin,
        sample: Option<[u8; 32]>,
    ) -> Result<()> {
        tx.execute_batch(SCHEMA)?;
        if let Some(refused) = self.lookup(tx)? {
            return Err(refused.into());
        }
        tx.execute(
            "INSERT INTO trigger_receipts(key, source, body, run_id) VALUES(?1,?2,?3,?4)",
            params![self.key, self.source, self.body, info.run_id],
        )?;
        save_origin(tx, info, origin, sample)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    Existing(String),
    Conflict,
    Busy,
    Full,
    Missed,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "trigger refused · {self:?}")
    }
}
impl std::error::Error for Refused {}

pub enum Admission {
    Pending(Box<Pending>),
    Refused(Refused),
}

/// Committed, exclusively owned, and with no effects launched yet. An
/// abandoned handle remains visible as an interrupted pending run.
pub struct Pending {
    journal: Journal<'static>,
    data: Snapshot,
}
impl Pending {
    pub fn id(&self) -> &str {
        &self.journal.info.run_id
    }
    pub fn execute(self, jobs: usize, cancel: &AtomicBool) -> Result<Saved> {
        drive(self.journal, self.data, jobs, cancel, &|_| {}, &[])
    }
}

impl RunScope {
    /// Check the requested delivery early to avoid a new run lock on every
    /// redelivery. The authoritative lookup and final operator check occur
    /// with the SQLite writer held. Both refusal paths leave no pending run.
    pub fn admit(
        &self,
        workflow: &Workflow,
        id: &str,
        delivery: Delivery,
        stop: &AtomicBool,
        confirm: impl FnOnce() -> Result<()>,
    ) -> Result<Admission> {
        self.admit_at(
            workflow,
            id,
            delivery,
            stop,
            confirm,
            crate::trigger::minute_now,
        )
    }

    pub(super) fn admit_at(
        &self,
        workflow: &Workflow,
        id: &str,
        delivery: Delivery,
        stop: &AtomicBool,
        confirm: impl FnOnce() -> Result<()>,
        now: impl FnOnce() -> i64,
    ) -> Result<Admission> {
        let trigger = workflow
            .triggers
            .iter()
            .find(|t| t.id() == id)
            .context("unknown trigger")?;
        let (event, slot, kind, body, minute) = match (&delivery.0, trigger) {
            (Payload::Schedule(m), Trigger::Schedule { cron, .. }) => {
                ensure!(Schedule::parse(cron)?.matches(*m), "not a scheduled minute");
                (
                    Event::Schedule {
                        trigger: id,
                        scheduled_at: utc_label(*m),
                        unix_minute: *m,
                    },
                    m.to_string(),
                    Kind::Schedule,
                    [0; 32],
                    Some(*m),
                )
            }
            (
                Payload::Webhook {
                    id: key,
                    body,
                    hash,
                },
                Trigger::Webhook { .. },
            ) => (
                Event::Webhook {
                    trigger: id,
                    delivery_id: key,
                    body,
                },
                key.clone(),
                Kind::Webhook,
                *hash,
                None,
            ),
            _ => anyhow::bail!("delivery does not match trigger"),
        };
        ensure!(!stop.load(Ordering::Acquire), "cancelled");
        let source = hash(self.context())?;
        let receipt = Receipt {
            scope: self,
            source,
            key: hash((source, id, kind, slot))?,
            body,
        };
        if let Some(db) = Local::existing()?
            && let Some(reason) = receipt.lookup(&db.conn)?
        {
            return Ok(Admission::Refused(reason));
        }
        let origin = Origin {
            id: id.into(),
            kind,
            input: trigger.input().map(str::to_owned),
            unix_minute: minute,
            replay_of: None,
        };
        let mut effective = workflow.clone();
        let sample = if let Some(name) = trigger.input() {
            let value = serde_json::from_slice(&serde_json::to_vec(&event)?)?;
            Some(replace(&mut effective, name, value).context("expected a JSON input")?)
        } else {
            None
        };
        let data = Snapshot::fresh(effective)?;
        let result = Journal::create_for(&self.source, &data, Some(stop), |tx, info| {
            self.check(info)?;
            info.check_directory()?;
            receipt.store(tx, info, origin, sample)?;
            confirm()?;
            if minute.is_some_and(|m| m != now()) {
                return Err(Refused::Missed.into());
            }
            Ok(())
        });
        match result {
            Ok(journal) => Ok(Admission::Pending(Box::new(Pending { journal, data }))),
            Err(e) => match e.downcast::<Refused>() {
                Ok(r) => Ok(Admission::Refused(r)),
                Err(e) => Err(e),
            },
        }
    }
}
