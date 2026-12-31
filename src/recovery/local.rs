//! The SQLite connection owns database locks. Separate flock handles own runs.
use std::fs::{File, TryLockError};
use std::io::ErrorKind;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags};

const APP_ID: i32 = i32::from_be_bytes(*b"WEAV");
const VERSION: i32 = 1;
const DATABASE: &str = "weave.sqlite3";

pub(super) struct Local {
    pub conn: Connection,
    pub(super) dir: PathBuf,
}

/// One live listener stays on the private directory and journal it armed
/// against. Stat only. Opening and closing a separate file descriptor could
/// release this process's SQLite locks.
#[derive(PartialEq, Eq)]
pub struct JournalPin {
    dir: (u64, u64),
    file: (u64, u64),
}

impl JournalPin {
    pub(super) fn read(dir: &Path) -> Result<Self> {
        let directory = dir.symlink_metadata()?;
        ensure!(directory.is_dir(), "journal directory changed");
        let path = dir.join(DATABASE);
        let file = Local::check_file(&path)?;
        Ok(Self {
            dir: (directory.dev(), directory.ino()),
            file: (file.dev(), file.ino()),
        })
    }

    pub fn current(&self) -> bool {
        let Some(path) = crate::storage::state_dir() else {
            return false;
        };
        Self::read(&path).is_ok_and(|pin| pin == *self)
    }
}

impl Local {
    pub fn open(schema: &str) -> Result<Self> {
        let dir = crate::storage::state_dir().context("set WEAVE_STATE_DIR or HOME")?;
        Self::open_in(&dir, schema)
    }

    fn check_file(db: &Path) -> Result<std::fs::Metadata> {
        let meta = db.symlink_metadata()?;
        ensure!(
            Self::private_file(&meta),
            "expected a private regular file owned by you with mode 0600 at {}",
            db.display()
        );
        Ok(meta)
    }

    fn private_file(meta: &std::fs::Metadata) -> bool {
        meta.is_file()
            && meta.nlink() == 1
            && meta.uid() == unsafe { libc::geteuid() }
            && meta.mode() & 0o777 == 0o600
    }

    /// Open only an existing journal. An empty history query must not create
    /// a state directory, schema, run lock or an empty database.
    pub fn existing() -> Result<Option<Self>> {
        let dir = crate::storage::state_dir().context("set WEAVE_STATE_DIR or HOME")?;
        let dir: PathBuf = std::path::absolute(dir)?.components().collect();
        if !dir.try_exists()? {
            return Ok(None);
        }
        let _guard = crate::storage::private_dir(&dir)?;
        let dir = dir.canonicalize()?;
        let db = dir.join(DATABASE);
        if !db.try_exists()? {
            return Ok(None);
        }
        Self::check_file(&db)?;
        let conn = Connection::open_with_flags(
            &db,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        conn.busy_timeout(Duration::from_secs(1))?;
        let app: i32 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let version: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!(app == APP_ID && version == VERSION, "incompatible journal");
        Ok(Some(Self { conn, dir }))
    }

    fn open_in(path: &Path, schema: &str) -> Result<Self> {
        Self::open_locked(path, schema, None)
    }

    pub fn for_request(schema: &str, cancel: &std::sync::atomic::AtomicBool) -> Result<Self> {
        let dir = crate::storage::state_dir().context("set WEAVE_STATE_DIR or HOME")?;
        Self::open_locked(&dir, schema, Some(cancel))
    }

    fn open_locked(
        path: &Path,
        schema: &str,
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<Self> {
        // Serialize first creation and the switch to WAL. Released before any run
        // or query, so opening a reader never requires the writer's transaction.
        let (dir, lock) = crate::storage::private_state(path)?;
        if let Some(cancel) = cancel {
            loop {
                ensure!(
                    !cancel.load(std::sync::atomic::Ordering::Acquire),
                    "cancelled"
                );
                match lock.try_lock() {
                    Ok(()) => break,
                    Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(5)),
                    Err(TryLockError::Error(e)) => return Err(e.into()),
                }
            }
        } else {
            lock.lock()?;
        }
        let db = dir.join(DATABASE);
        // Closing *any* descriptor for an existing DB can release this process's
        // POSIX locks. O_EXCL only gives us a descriptor on first creation.
        if let Err(e) = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&db)
            && e.kind() != ErrorKind::AlreadyExists
        {
            return Err(e).with_context(|| format!("cannot create {}", db.display()));
        }
        Self::check_file(&db)?;
        let mut conn = Connection::open_with_flags(
            &db,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .with_context(|| format!("cannot open {}", db.display()))?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA fullfsync=ON; PRAGMA synchronous=FULL;",
        )?;

        let app: i32 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let version: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let empty = app == 0
            && version == 0
            && conn.query_row("SELECT NOT EXISTS (SELECT 1 FROM sqlite_schema)", [], |r| {
                r.get(0)
            })?;
        ensure!(
            empty || (app == APP_ID && version == VERSION),
            "incompatible journal {} (application ID {app}, schema version {version})",
            db.display()
        );
        let mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        ensure!(mode == "wal", "journal requires SQLite WAL support");
        if empty {
            // Another process could have just created our directory and died
            // before persisting its entry.
            File::open(dir.parent().context("expected journal parent")?)?.sync_all()?;
            let tx = conn.transaction()?;
            tx.execute_batch(schema)?;
            tx.pragma_update(None, "application_id", APP_ID)?;
            tx.pragma_update(None, "user_version", VERSION)?;
            tx.commit()?;
        }
        lock.sync_all()?;
        Ok(Self { conn, dir })
    }

    pub fn try_claim(&self, id: &str) -> Result<Option<File>> {
        self.try_lock(id, true, File::try_lock)
    }

    pub fn try_read(&self, id: &str) -> Result<Option<File>> {
        self.try_lock(id, true, File::try_lock_shared)
    }

    /// An activity query never creates a missing owner lock. An incomplete
    /// restore is insufficient evidence to classify an owner as gone.
    pub fn try_observe(&self, id: &str) -> Result<Option<File>> {
        self.try_lock(id, false, File::try_lock_shared)
    }

    fn try_lock(
        &self,
        id: &str,
        create: bool,
        lock: fn(&File) -> std::result::Result<(), TryLockError>,
    ) -> Result<Option<File>> {
        ensure!(
            id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "invalid run ID (expected 16 lowercase hex digits)"
        );
        // Never unlink: another opener could still be holding the old inode.
        let file = File::options()
            .read(!create)
            .write(create)
            .create(create)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.dir.join(format!("{id}.lock")))?;
        ensure!(Self::private_file(&file.metadata()?), "invalid run lock");
        match lock(&file) {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::Barrier;

    const SCHEMA: &str = "CREATE TABLE t(value INTEGER);";
    const RUN: &str = "0123456789abcdef";

    #[test]
    fn simultaneous_first_open_and_live_readers() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("state/weave");
        let barrier = Barrier::new(8);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    barrier.wait();
                    let local = Local::open_in(&path, SCHEMA).unwrap();
                    local.conn.execute("INSERT INTO t VALUES (1)", []).unwrap();
                });
            }
        });
        let mut writer = Local::open_in(&path, SCHEMA)?;
        let tx = writer.conn.transaction()?;
        tx.execute("DELETE FROM t", [])?;
        let reader = Local::open_in(&path, SCHEMA)?;
        let count: i32 = reader
            .conn
            .query_row("SELECT count(*) FROM t", [], |r| r.get(0))?;
        assert_eq!(count, 8);
        for (key, expected) in [
            ("journal_mode", "wal"),
            ("synchronous", "2"),
            ("fullfsync", "1"),
            ("foreign_keys", "1"),
        ] {
            let actual: String = reader.conn.query_row(
                &format!("SELECT CAST({key} AS TEXT) FROM pragma_{key}"),
                [],
                |r| r.get(0),
            )?;
            assert_eq!(actual, expected);
        }
        Ok(())
    }

    #[test]
    fn claims_are_exclusive_per_run_until_dropped() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("state");
        let owner = Local::open_in(&path, SCHEMA)?;
        let other = Local::open_in(&path, SCHEMA)?;
        for bad in ["", "../3456789abcdef", "0123456789abcdeF", "123"] {
            assert!(owner.try_claim(bad).is_err());
        }
        let claim = owner.try_claim(RUN)?.unwrap();
        assert!(other.try_claim(RUN)?.is_none());
        assert!(other.try_read(RUN)?.is_none());
        assert!(other.try_claim("0000000000000000")?.is_some());
        drop(claim);
        let read = owner.try_read(RUN)?.unwrap();
        assert!(other.try_read(RUN)?.is_some());
        assert!(other.try_claim(RUN)?.is_none());
        drop(read);
        assert!(other.try_claim(RUN)?.is_some());
        Ok(())
    }

    #[test]
    fn rejects_public_paths_and_links_without_changing_them() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("state");
        let db = path.join(DATABASE);
        drop(Local::open_in(&path, SCHEMA)?);
        for (item, expected) in [(&path, 0o700), (&db, 0o600)] {
            assert_eq!(item.metadata()?.mode() & 0o777, expected);
            fs::set_permissions(item, fs::Permissions::from_mode(expected | 0o044))?;
            assert!(Local::open_in(&path, SCHEMA).is_err());
            assert_eq!(item.metadata()?.mode() & 0o777, expected | 0o044);
            fs::set_permissions(item, fs::Permissions::from_mode(expected))?;
        }
        let link = temp.path().join("link");
        symlink(&path, &link)?;
        assert!(Local::open_in(&link, SCHEMA).is_err());
        assert!(Local::open_in(&link.join(""), SCHEMA).is_err());
        let target = path.join("other");
        fs::rename(&db, &target)?;
        symlink(&target, &db)?;
        assert!(Local::open_in(&path, SCHEMA).is_err());
        Ok(())
    }

    #[test]
    fn refuses_unknown_journals_and_recovers_interrupted_initialization() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("state");
        assert!(Local::open_in(&path, "CREATE TABLE t(x); BROKEN;").is_err());
        let local = Local::open_in(&path, SCHEMA)?;
        for (app, version) in [(APP_ID, VERSION + 1), (42, VERSION), (0, 0)] {
            local.conn.pragma_update(None, "application_id", app)?;
            local.conn.pragma_update(None, "user_version", version)?;
            assert!(Local::open_in(&path, "CREATE TABLE other(x);").is_err());
            assert!(!local.conn.table_exists(None, "other")?);
        }
        Ok(())
    }
}
