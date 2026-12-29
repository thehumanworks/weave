//! Each transaction advances a run header and all affected steps together.
//! Historical successes stay in place, including on a retry of another branch.
use std::{
    collections::BTreeMap,
    fs::File,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Deserialize;

use super::{Event, Snapshot, Status, Summary, local::Local};
use crate::{
    adapter, document,
    engine::{Record, State},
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

fn source(path: &Path) -> Result<PathBuf> {
    // An editor may run an as-yet unsaved file.
    let path = std::path::absolute(path)?;
    Ok(match (path.parent(), path.file_name()) {
        (Some(dir), Some(name)) => dir.canonicalize().unwrap_or_else(|_| dir.into()).join(name),
        _ => path,
    })
}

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

    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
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
        })
    }

    fn get(conn: &Connection, id: &str) -> Result<Self> {
        conn.query_row("SELECT * FROM runs WHERE run_id=?1", [id], Self::read)
            .optional()?
            .with_context(|| format!("no saved run {id}"))
    }

    // Even revisions are commits. The intervening odd token represents loss
    // of ownership without a commit. A live preview cannot authorize an
    // orphan decision, and read-only inspection need never repair the DB.
    fn owner_gone(&mut self) {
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
            "stale revision for run {}. Inspect revision {} before continuing",
            self.run_id,
            self.revision
        );
        Ok(())
    }
}

pub fn list(file: Option<&Path>) -> Result<Vec<Summary>> {
    let db = Local::open(SCHEMA)?;
    let file = file.map(source).transpose()?;
    let mut rows = db
        .conn
        .prepare(
            "SELECT run_id, revision, status, created, source, cwd, identity
         FROM runs WHERE ?1 IS NULL OR source=?1 ORDER BY rowid DESC",
        )?
        .query_map([file.as_deref().map(path_text).transpose()?], Summary::read)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for info in &mut rows {
        if matches!(info.status, Status::Running | Status::RollingBack)
            && let Some(_guard) = db.try_read(&info.run_id)?
        {
            // Recheck in case the owner finished during the initial scan.
            *info = Summary::get(&db.conn, &info.run_id)?;
            info.owner_gone();
        }
    }
    Ok(rows)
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
    let plan = workflow.validate()?;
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
    Ok(Snapshot {
        workflow,
        plan,
        records,
        rollback,
    })
}

pub fn show(id: &str) -> Result<super::Saved> {
    let (info, data) = read(id)?;
    Ok(data.saved(info))
}

pub(super) fn read(id: &str) -> Result<(Summary, Snapshot)> {
    let mut db = Local::open(SCHEMA)?;
    // A reader must never look like a live writer to another reader. Pin
    // the SQLite snapshot before releasing the short shared lock.
    let guard = db.try_read(id)?;
    let tx = db.conn.transaction()?;
    let mut info = Summary::get(&tx, id)?;
    if guard.is_some() {
        info.owner_gone();
    }
    drop(guard);
    let data = snapshot(&tx, &info)?;
    Ok((info, data))
}

pub(super) struct Journal {
    db: Local,
    _guard: File,
    pub info: Summary,
}

impl Journal {
    pub fn check_evidence(&self, path: &Path) -> Result<()> {
        crate::plan::check_outside_state(path, &self.db.dir)
    }

    pub fn store(&self) -> crate::storage::Store {
        crate::storage::Store::for_run(&self.db.dir, &self.info.run_id)
    }

    pub fn create(file: &Path, data: &Snapshot) -> Result<Self> {
        let bytes = document::encode(&data.workflow)?;
        let (cwd, identity) = working_directory()?;
        let source = source(file)?;
        data.plan.check_at(Some(&source))?;
        let mut db = Local::open(SCHEMA)?;
        let id: String = db
            .conn
            .query_row("SELECT lower(hex(randomblob(8)))", [], |row| row.get(0))?;
        let guard = db.try_claim(&id)?.context("run ID collision")?;
        let tx = db.conn.transaction()?;
        tx.execute(
            "INSERT INTO runs(run_id, revision, status, source, cwd, identity, snapshot) VALUES (?1,2,'running',?2,?3,?4,?5)",
            params![id, path_text(&source)?,path_text(&cwd)?,identity,bytes])?;
        let info = Summary::get(&tx, &id)?;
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
        tx.commit()?;
        Ok(Self {
            db,
            _guard: guard,
            info,
        })
    }

    pub fn claim(id: &str, revision: Option<u64>) -> Result<Self> {
        let db = Local::open(SCHEMA)?;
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
        })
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

    fn commit<'a>(
        &mut self,
        status: Status,
        action: &str,
        phase: &str,
        changes: impl IntoIterator<Item = (&'a str, &'a Record)>,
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
        insert(&tx, &next, action, phase, changes)?;
        tx.commit()
            .with_context(|| format!("cannot commit {action} for run {}", next.run_id))?;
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
