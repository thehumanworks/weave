//! The SQLite connection owns database locks. Separate flock handles own runs.
use std::env;
use std::fs::{self, File, TryLockError};
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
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

impl Local {
    pub fn open(schema: &str) -> Result<Self> {
        let var = |name| {
            env::var_os(name)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        };
        let dir = if let Some(dir) = var("WEAVE_STATE_DIR") {
            dir
        } else if let Some(root) = var("XDG_STATE_HOME").filter(|p| p.is_absolute()) {
            root.join("weave")
        } else {
            var("HOME")
                .context("set WEAVE_STATE_DIR or HOME")?
                .join(".local/state/weave")
        };
        Self::open_in(&dir, schema)
    }

    fn open_in(path: &Path, schema: &str) -> Result<Self> {
        // A trailing slash lets the OS follow a final symlink despite O_NOFOLLOW.
        let path: PathBuf = std::path::absolute(path)?.components().collect();
        let lock = private_dir(&path)?;
        // Serialize first creation and the switch to WAL. Released before any run
        // or query, so opening a reader never requires the writer's transaction.
        lock.lock()?;
        let dir = path.canonicalize()?;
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
        let meta = db.symlink_metadata()?;
        ensure!(
            meta.is_file()
                && meta.nlink() == 1
                && meta.uid() == unsafe { libc::geteuid() }
                && meta.mode() & 0o777 == 0o600,
            "expected a private regular file owned by you with mode 0600 at {}",
            db.display()
        );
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
        self.try_lock(id, File::try_lock)
    }

    pub fn try_read(&self, id: &str) -> Result<Option<File>> {
        self.try_lock(id, File::try_lock_shared)
    }

    fn try_lock(
        &self,
        id: &str,
        lock: fn(&File) -> std::result::Result<(), TryLockError>,
    ) -> Result<Option<File>> {
        ensure!(
            id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "invalid run ID (expected 16 lowercase hex digits)"
        );
        // Never unlink: another opener could still be holding the old inode.
        let file = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.dir.join(format!("{id}.lock")))?;
        match lock(&file) {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }
}

fn private_dir(path: &Path) -> Result<File> {
    let missing = path.ancestors().take_while(|p| !p.is_dir()).count();
    if missing > 0 {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .with_context(|| format!("cannot create state directory {}", path.display()))?;
        // Persist missing XDG ancestors. The initializer syncs our own parent.
        for parent in path.ancestors().skip(2).take(missing - 1) {
            File::open(parent)?.sync_all()?;
        }
    }
    let dir = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
        .with_context(|| format!("cannot open state directory {}", path.display()))?;
    let meta = dir.metadata()?;
    ensure!(
        meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o777 == 0o700,
        "state directory {} must be owned by you with mode 0700. Set WEAVE_STATE_DIR to a new private directory",
        path.display()
    );
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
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
