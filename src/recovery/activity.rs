//! A bounded view of admitted deliveries. The journal cannot identify
//! idle listeners, rejected requests, or schedule slots skipped upstream.
use super::{RunScope, Saved, Status, Summary, delivery, local::Local};
use anyhow::{Context, Result, ensure};
use rusqlite::params;
use serde::Serialize;

const RECENT: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TriggerRun {
    pub run_id: String,
    pub revision: u64,
    pub created: i64,
    pub status: Status,
    pub trigger: delivery::Origin,
}

impl TryFrom<&Summary> for TriggerRun {
    type Error = anyhow::Error;

    fn try_from(info: &Summary) -> Result<Self> {
        ensure!(delivery::valid_run_id(&info.run_id), "invalid trigger run");
        Ok(Self {
            run_id: info.run_id.clone(),
            revision: info.revision,
            created: info.created,
            status: info.status,
            trigger: info.trigger.clone().context("missing trigger origin")?,
        })
    }
}

/// Paths, event values, outputs and delivery keys stay out of this projection.
/// The blocker may also be in recent. It can predate every entry on the page.
#[derive(Debug, Serialize)]
pub struct Activity {
    pub listener: &'static str,
    pub blocker: Option<TriggerRun>,
    pub recent: Vec<TriggerRun>,
}

impl RunScope {
    /// Take a single SQL snapshot for the page and the independent admission
    /// query. End the read before probing a live owner. Never block a worker
    /// to keep this advisory view current.
    pub fn activity(&self) -> Result<Activity> {
        let mut result = Activity {
            listener: "unknown",
            blocker: None,
            recent: vec![],
        };
        let Some(mut db) = Local::existing()? else {
            return Ok(result);
        };
        let tx = db.conn.transaction()?;
        if !delivery::supported(&tx)? {
            return Ok(result);
        }
        let (cwd, identity, source) = self.context();
        let mut rows = tx
            .prepare(
                "SELECT run_id, revision, status, created, source, cwd, identity
             FROM runs JOIN trigger_origins USING(run_id)
             WHERE source=?1 AND cwd=?2 AND identity=?3
             ORDER BY runs.rowid DESC LIMIT ?4",
            )?
            .query_map(
                params![
                    source.to_str().context("expected UTF-8 source")?,
                    cwd.to_str().context("expected UTF-8 cwd")?,
                    identity,
                    RECENT
                ],
                Summary::read,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        delivery::origins(&tx, &mut rows)?;
        let count = rows.len();
        let blocker = delivery::busy(&tx, self.context(), "")?;
        if let Some(id) = &blocker
            && !rows.iter().any(|r| &r.run_id == id)
        {
            rows.push(Summary::get(&tx, id)?);
        }
        tx.commit()?;

        for (i, mut info) in rows.into_iter().enumerate() {
            self.check(&info)?;
            if matches!(info.status, Status::Running | Status::RollingBack)
                && let Some(_guard) = db.try_observe(&info.run_id)?
            {
                // The writer may have finished between the read and the
                // probe. Never project an interruption onto a newer commit.
                ensure!(
                    Summary::get(&db.conn, &info.run_id)? == info,
                    "activity changed"
                );
                info.owner_gone();
            }
            let item = TriggerRun::try_from(&info)?;
            if Some(&item.run_id) == blocker.as_ref() {
                result.blocker = Some(item.clone());
            }
            if i < count {
                result.recent.push(item);
            }
        }
        Ok(result)
    }

    /// A new delivery must never take the place of a selected row. Always
    /// load by its complete ID, from this scope, and compare the revision
    /// including the owner-loss bit before opening existing recovery tools.
    pub fn open_activity(&self, row: &TriggerRun) -> Result<Saved> {
        // Like local Runs, an explicit selection can open large saved
        // outputs. Remote inspection retains its separate size bound.
        let db = Local::existing()?.context("no journal")?;
        self.check(&Summary::get(&db.conn, &row.run_id)?)?;
        let guard = db.try_observe(&row.run_id)?;
        let (info, data) = super::journal::read_locked(db, &row.run_id, guard, |_, info| {
            self.check(info)?;
            ensure!(
                TriggerRun::try_from(info)? == *row,
                super::StaleRevision("activity changed".into())
            );
            Ok(())
        })?;
        Ok(data.saved(info))
    }
}
