//! Each transaction advances a run header and all affected steps together.
//! Historical successes stay in place, including on a retry of another branch.
use std::{
    collections::BTreeMap,
    fs::File,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Deserialize;

use super::{Event, Snapshot, Status, Summary, local::Local};
use crate::{
    adapter, document,
    engine::{Record, State},
    storage::workflow_path,
};

const SCHEMA: &str = "
CREATE TABLE runs (
    run_id TEXT PRIMARY KEY, revision INTEGER NOT NULL CHECK (revision>0 AND revision%2=0), status TEXT NOT NULL,
    created INTEGER NOT NULL DEFAULT (unixepoch()), source TEXT NOT NULL,
    cwd TEXT NOT NULL, identity TEXT NOT NULL, snapshot BLOB NOT NULL
) STRICT;
CREATE INDEX by_source ON runs(source);
CREATE TABLE events (
    run_id TEXT NOT NULL REFERENCES runs ON DELETE CASCADE,
    revision INTEGER NOT NULL CHECK (revision>0 AND revision%2=0), action TEXT NOT NULL,
    phase TEXT NOT NULL CHECK (phase IN ('forward', 'rollback')),
    step TEXT NOT NULL, record TEXT NOT NULL CHECK(json_valid(record)),
    PRIMARY KEY (run_id, phase, step, revision)
) STRICT;
CREATE INDEX history ON events(run_id, revision);
";

fn path_text(path: &Path) -> Result<&str> {
    path.to_str().context("saved runs require UTF-8 paths")
}

fn working_directory() -> Result<(PathBuf, String)> {
    let path = std::env::current_dir()?.canonicalize()?;
    let meta = std::fs::metadata(".")?;
    Ok((path, format!("{}:{}", meta.dev(), meta.ino())))
}

impl Summary {
    pub fn check_directory(&self) -> Result<()> {
        let (path, identity) = working_directory()?;
        ensure!(
            self.cwd == path && self.identity == identity,
            "run {} requires the original working directory {}",
            self.run_id,
            self.cwd.display()
        );
        Ok(())
    }

    pub(super) fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        let text: String = row.get("status")?;
        let status = Status::deserialize(serde::de::value::StrDeserializer::<
            serde::de::value::Error,
        >::new(&text))
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(e))
        })?;
        Ok(Self {
            run_id: row.get("run_id")?,
            revision: row.get("revision")?,
            status,
            created: row.get("created")?,
            source: PathBuf::from(row.get::<_, String>("source")?),
            cwd: PathBuf::from(row.get::<_, String>("cwd")?),
            identity: row.get("identity")?,
            trigger: None,
            sample: None,
        })
    }

    pub(super) fn get(conn: &Connection, id: &str) -> Result<Self> {
        let mut info=conn.query_row("SELECT run_id, revision, status, created, source, cwd, identity FROM runs WHERE run_id=?1", [id], Self::read)
            .optional()?
            .with_context(|| format!("no saved run {id}"))?;
        super::delivery::origins(conn, std::slice::from_mut(&mut info))?;
        Ok(info)
    }

    // Even revisions are commits. The intervening odd token represents loss
    // of ownership without a commit. A live preview cannot authorize an
    // orphan decision, and read-only inspection need never repair the DB.
    pub(super) fn owner_gone(&mut self) {
        self.status = match self.status {
            Status::Running => Status::Interrupted,
            Status::RollingBack => Status::RollbackInterrupted,
            _ => return,
        };
        self.revision += 1;
    }

    pub(super) fn expect(&self, revision: Option<u64>) -> Result<()> {
        ensure!(
            revision.is_none_or(|n| self.revision == n),
            super::StaleRevision(format!(
                "stale revision for run {}. Inspect revision {} before continuing",
                self.run_id, self.revision
            ))
        );
        Ok(())
    }
}

pub fn list(file: Option<&Path>) -> Result<Vec<Summary>> {
    let db = Local::open(SCHEMA)?;
    let file = file.map(workflow_path).transpose()?;
    let mut rows = db
        .conn
        .prepare(
            "SELECT run_id, revision, status, created, source, cwd, identity
         FROM runs WHERE ?1 IS NULL OR source=?1 ORDER BY rowid DESC",
        )?
        .query_map([file.as_deref().map(path_text).transpose()?], Summary::read)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    refresh_owners(&db, &mut rows)?;
    Ok(rows)
}

fn refresh_owners(db: &Local, rows: &mut [Summary]) -> Result<()> {
    super::delivery::origins(&db.conn, rows)?;
    for info in rows {
        if matches!(info.status, Status::Running | Status::RollingBack)
            && let Some(_guard) = db.try_read(&info.run_id)?
        {
            // Recheck in case the owner finished during the initial scan.
            *info = Summary::get(&db.conn, &info.run_id)?;
            info.owner_gone();
        }
    }
    Ok(())
}

/// A named source in its original working directory. History follows a
/// file name across edits, while authorization checks the saved revision.
pub struct RunScope {
    pub(super) source: PathBuf,
    cwd: PathBuf,
    identity: String,
}

impl RunScope {
    pub fn new(file: &Path) -> Result<Self> {
        let (cwd, identity) = working_directory()?;
        Ok(Self {
            source: workflow_path(file)?,
            cwd,
            identity,
        })
    }

    /// Stable workspace and source-name identity for local approvals.
    pub fn context(&self) -> (&Path, &str, &Path) {
        (&self.cwd, &self.identity, &self.source)
    }

    /// The journal location is part of a foreground operator's selection.
    pub fn state_path(&self) -> Result<PathBuf> {
        let state = crate::storage::state_dir().context("set WEAVE_STATE_DIR or HOME")?;
        Ok(std::path::absolute(state)?.components().collect())
    }

    /// Create state only for an approved foreground session, before ready.
    pub fn pin_journal(&self, cancel: &AtomicBool) -> Result<super::JournalPin> {
        let db = Local::for_request(SCHEMA, cancel)?;
        super::JournalPin::read(&db.dir)
    }

    pub(super) fn check(&self, info: &Summary) -> Result<()> {
        ensure!(
            info.source == self.source && info.cwd == self.cwd && info.identity == self.identity,
            "run is outside this workspace or workflow"
        );
        Ok(())
    }

    pub fn list(&self, offset: usize, limit: usize) -> Result<Vec<Summary>> {
        ensure!(
            offset <= 4096 && (1..=65).contains(&limit),
            "history page out of range"
        );
        let Some(db) = Local::existing()? else {
            return Ok(vec![]);
        };
        let mut rows=db.conn.prepare(
            "SELECT run_id, revision, status, created, source, cwd, identity
             FROM runs WHERE source=?1 AND cwd=?2 AND identity=?3 ORDER BY rowid DESC LIMIT ?4 OFFSET ?5"
        )?.query_map(params![path_text(&self.source)?,path_text(&self.cwd)?,self.identity,limit,offset],Summary::read)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
        refresh_owners(&db, &mut rows)?;
        for row in &rows {
            self.check(row)?;
        }
        Ok(rows)
    }

    pub(super) fn read(&self, id: &str) -> Result<(Summary, Snapshot)> {
        let db = Local::existing()?.context("no journal")?;
        // Never create a lock file for a guessed or out-of-scope ID.
        self.check(&Summary::get(&db.conn, id)?)?;
        read_from(db, id, Some(self))
    }

    pub fn show(&self, id: &str) -> Result<super::Saved> {
        let (info, data) = self.read(id)?;
        Ok(data.saved(info))
    }
}

pub fn history(id: &str) -> Result<Vec<Event>> {
    let mut db = Local::open(SCHEMA)?;
    let tx = db.conn.transaction()?;
    Summary::get(&tx, id)?;
    let mut stmt=tx.prepare(
        "SELECT revision, action, phase, step, record FROM events WHERE run_id=?1 ORDER BY revision,rowid")?;
    let mut rows = stmt.query([id])?;
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        result.push(Event {
            revision: row.get(0)?,
            action: row.get(1)?,
            phase: row.get(2)?,
            step: row.get(3)?,
            record: serde_json::from_str(row.get_ref(4)?.as_str()?)?,
        });
    }
    Ok(result)
}

fn snapshot(conn: &Connection, info: &Summary) -> Result<Snapshot> {
    let bytes: Vec<u8> = conn.query_row(
        "SELECT snapshot FROM runs WHERE run_id=?1",
        [&info.run_id],
        |r| r.get(0),
    )?;
    let workflow = document::parse(&bytes)?;
    let plan = workflow.compile_plan()?;
    // This index lookup reads only the newest record for each (phase,step).
    let mut stmt=conn.prepare(
        "SELECT e.phase,e.step,e.record FROM events e JOIN (
             SELECT phase, step, max(revision) AS rev FROM events
             WHERE run_id=?1 GROUP BY phase,step
         ) latest ON e.run_id=?1 AND e.phase=latest.phase AND e.step=latest.step AND e.revision=latest.rev")?;
    let mut rows = stmt.query([&info.run_id])?;
    let mut forward = BTreeMap::new();
    let mut rollback = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(1)?;
        let mut record: Record = serde_json::from_str(row.get_ref(2)?.as_str()?)?;
        if matches!(record.state, State::Running)
            && matches!(
                info.status,
                Status::Interrupted | Status::RollbackInterrupted
            )
        {
            record.state = State::Unknown;
        }
        match row.get_ref(0)?.as_str()? {
            "forward" => forward.insert(id, record),
            "rollback" => rollback.insert(id, record),
            _ => anyhow::bail!("invalid journal phase"),
        };
    }
    let mut records = Vec::with_capacity(plan.len());
    for step in &plan.steps {
        let rec = forward
            .remove(&step.id)
            .with_context(|| format!("missing run record for {}", step.id))?;
        if let Some(value) = rec.state.value() {
            adapter::check_output(&step.task, value)?;
        }
        records.push(rec);
    }
    ensure!(forward.is_empty(), "unexpected step in journal");
    let mut snapshot = Snapshot {
        workflow,
        plan,
        records,
        rollback,
    };
    snapshot.with_run(1, |run| run.check_evidence())?;
    Ok(snapshot)
}

pub fn show(id: &str) -> Result<super::Saved> {
    let (info, data) = read(id)?;
    Ok(data.saved(info))
}

pub(super) fn read(id: &str) -> Result<(Summary, Snapshot)> {
    read_from(Local::open(SCHEMA)?, id, None)
}

fn check_size(tx: &Connection, id: &str) -> Result<()> {
    // Bound retained data before retrieving or decoding untrusted large
    // records. Ordinary CLI inspection remains available for larger runs.
    let size:i64=tx.query_row(
            "SELECT length(snapshot) + coalesce((
                 SELECT sum(length(CAST(e.record AS BLOB))) FROM events e JOIN (
                    SELECT phase, step, max(revision) AS rev FROM events WHERE run_id=?1 GROUP BY phase,step
                 ) latest ON e.run_id=?1 AND e.phase=latest.phase AND e.step=latest.step AND e.revision=latest.rev
             ), 0) FROM runs WHERE run_id=?1",[id],|r|r.get(0))?;
    ensure!(
        size <= 32 * 1024 * 1024,
        "saved data exceeds inspection limit"
    );
    Ok(())
}

fn read_from(db: Local, id: &str, scope: Option<&RunScope>) -> Result<(Summary, Snapshot)> {
    let guard = db.try_read(id)?;
    read_locked(db, id, guard, |tx, info| {
        if let Some(scope) = scope {
            scope.check(info)?;
            check_size(tx, id)?;
        }
        Ok(())
    })
}

pub(super) fn read_locked(
    mut db: Local,
    id: &str,
    guard: Option<File>,
    check: impl FnOnce(&Connection, &Summary) -> Result<()>,
) -> Result<(Summary, Snapshot)> {
    // A reader must never look like a live writer to another reader. Pin
    // the SQLite snapshot before releasing the short shared lock.
    let tx = db.conn.transaction()?;
    let mut info = Summary::get(&tx, id)?;
    if guard.is_some() {
        info.owner_gone();
    }
    drop(guard);
    check(&tx, &info)?;
    let data = snapshot(&tx, &info)?;
    Ok((info, data))
}

pub(super) struct Journal<'a> {
    db: Local,
    _guard: File,
    pub info: Summary,
    // Only the first scoped recovery mutation is provisional. Never discard
    // an outcome or a subsequent stop record from an admitted worker.
    admission: Option<&'a AtomicBool>,
}

impl<'a> Journal<'a> {
    pub fn check_evidence(&self, path: &Path) -> Result<()> {
        crate::plan::check_outside_state(path, &self.db.dir)
    }

    pub fn store(&self) -> crate::storage::Store {
        crate::storage::Store::for_run(&self.db.dir, &self.info.run_id)
    }

    pub fn create(file: &Path, data: &Snapshot) -> Result<Self> {
        Self::create_for(file, data, None, |_, _| Ok(()))
    }

    pub fn create_for(
        file: &Path,
        data: &Snapshot,
        cancel: Option<&AtomicBool>,
        confirm: impl FnOnce(&Connection, &mut Summary) -> Result<()>,
    ) -> Result<Self> {
        let bytes = document::encode(&data.workflow)?;
        let (cwd, identity) = working_directory()?;
        let source = workflow_path(file)?;
        data.plan.check_at(Some(&source))?;
        let mut db = if let Some(cancel) = cancel {
            let db = Local::for_request(SCHEMA, cancel)?;
            ensure!(!cancel.load(Ordering::Acquire), "cancelled");
            db
        } else {
            Local::open(SCHEMA)?
        };
        let id: String = db
            .conn
            .query_row("SELECT lower(hex(randomblob(8)))", [], |row| row.get(0))?;
        let guard = db.try_claim(&id)?.context("run ID collision")?;
        let tx = db.conn.transaction()?;
        tx.execute(
            "INSERT INTO runs(run_id, revision, status, source, cwd, identity, snapshot) VALUES (?1,2,'running',?2,?3,?4,?5)",
            params![id, path_text(&source)?,path_text(&cwd)?,identity,bytes])?;
        let mut info = Summary::get(&tx, &id)?;
        insert(
            &tx,
            &info,
            "create",
            "forward",
            data.plan
                .steps
                .iter()
                .map(|s| s.id.as_str())
                .zip(&data.records),
        )?;
        // The INSERT may have waited for another SQLite writer. Nothing is
        // visible yet. Dropping this transaction on refusal leaves no run.
        confirm(&tx, &mut info)?;
        ensure!(
            !cancel.is_some_and(|stop| stop.load(Ordering::Acquire)),
            "cancelled"
        );
        tx.commit()?;
        Ok(Self {
            db,
            _guard: guard,
            info,
            admission: None,
        })
    }

    pub fn claim(id: &str, revision: Option<u64>) -> Result<Self> {
        Self::claim_from(Local::open(SCHEMA)?, id, revision)
    }

    pub fn claim_for(id: &str, revision: u64, cancel: &'a AtomicBool) -> Result<Self> {
        let mut claim = Self::claim_from(Local::for_request(SCHEMA, cancel)?, id, Some(revision))?;
        claim.admission = Some(cancel);
        Ok(claim)
    }

    fn claim_from(db: Local, id: &str, revision: Option<u64>) -> Result<Self> {
        let guard = db
            .try_claim(id)?
            .with_context(|| format!("run {id} is busy"))?;
        let mut info = Summary::get(&db.conn, id)?;
        info.owner_gone();
        info.expect(revision)?;
        Ok(Self {
            db,
            _guard: guard,
            info,
            admission: None,
        })
    }

    pub fn load_scoped(&self) -> Result<Snapshot> {
        check_size(&self.db.conn, &self.info.run_id)?;
        self.load()
    }

    pub fn load(&self) -> Result<Snapshot> {
        snapshot(&self.db.conn, &self.info)
    }

    pub fn forward(
        &mut self,
        status: Status,
        action: &str,
        plan: &crate::plan::Plan,
        records: &[Record],
        changed: &[usize],
    ) -> Result<()> {
        self.commit(
            status,
            action,
            "forward",
            changed
                .iter()
                .map(|&i| (plan.steps[i].id.as_str(), &records[i])),
        )
    }

    pub fn rollback(
        &mut self,
        status: Status,
        action: &str,
        entry: Option<(&str, &Record)>,
    ) -> Result<()> {
        self.commit(status, action, "rollback", entry)
    }

    fn commit<'r>(
        &mut self,
        status: Status,
        action: &str,
        phase: &str,
        changes: impl IntoIterator<Item = (&'r str, &'r Record)>,
    ) -> Result<()> {
        let previous = self.info.revision & !1;
        let mut next = self.info.clone();
        next.status = status;
        next.revision = previous + 2;
        let tx = self.db.conn.transaction()?;
        let updated = tx.execute(
            "UPDATE runs SET revision=?1, status=?2 WHERE run_id=?3 AND revision=?4",
            params![next.revision, status.label(), next.run_id, previous],
        )?;
        ensure!(updated == 1, "run changed under writer lock");
        super::delivery::check_reentry(&tx, &self.info, status)?;
        insert(&tx, &next, action, phase, changes)?;
        // Check after acquiring SQLite's writer, including on a resumed
        // rollback where the first transition is a hook intent.
        if let Some(stop) = self.admission {
            ensure!(!stop.load(Ordering::Acquire), "cancelled");
        }
        tx.commit()
            .with_context(|| format!("cannot commit {action} for run {}", next.run_id))?;
        self.admission = None;
        self.info = next;
        Ok(())
    }
}

fn insert<'a>(
    conn: &Connection,
    info: &Summary,
    action: &str,
    phase: &str,
    changes: impl IntoIterator<Item = (&'a str, &'a Record)>,
) -> Result<()> {
    let mut stmt = conn.prepare_cached(
        "INSERT INTO events (run_id,revision,action,phase,step,record) VALUES (?1,?2,?3,?4,?5,?6)",
    )?;
    for (id, record) in changes {
        stmt.execute(params![
            info.run_id,
            info.revision,
            action,
            phase,
            id,
            serde_json::to_string(record)?
        ])?;
    }
    Ok(())
}

pub fn forget(id: &str, revision: Option<u64>) -> Result<()> {
    let journal = Journal::claim(id, revision)?;
    ensure!(
        !journal.load()?.unknown(),
        "resolve unknown effects before forgetting this run"
    );
    journal
        .db
        .conn
        .execute("DELETE FROM runs WHERE run_id=?1", [id])?;
    journal
        .store()
        .remove()
        .context("removed journal entries but could not clean up private media")
}
