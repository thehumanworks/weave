use redb::{Database, Durability, ReadOnlyDatabase, ReadableDatabase, TableDefinition};
use rusqlite::{Connection, params};
use std::{fs, path::Path, time::Instant};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const EVENTS: TableDefinition<u64, &[u8]> = TableDefinition::new("events");

fn kib(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap().len())
        .sum::<u64>()
        / 1024
}

fn trial(dir: &Path, mode: &str, events: &[Vec<u8>], probe: bool) -> Result<()> {
    let path = dir.join("store");
    let start = Instant::now();
    let (init, writes, live);
    if mode == "redb" {
        let db = Database::create(&path)?;
        let tx = db.begin_write()?;
        tx.open_table(EVENTS)?;
        tx.commit()?;
        init = start.elapsed();
        let t = Instant::now();
        for (k, v) in events.iter().enumerate() {
            let mut tx = db.begin_write()?;
            tx.set_durability(Durability::Immediate)?;
            tx.open_table(EVENTS)?.insert(k as u64, v.as_slice())?;
            tx.commit()?;
        }
        writes = t.elapsed();
        live = kib(dir);
        if probe {
            eprintln!(
                "redb reader while writing: {:?}",
                ReadOnlyDatabase::open(&path).err()
            );
        }
    } else {
        let db = Connection::open(&path)?;
        let journal = if mode == "sqlite-delete-full" {
            "delete"
        } else {
            "wal"
        };
        let flush = mode != "sqlite-wal";
        db.pragma_update(None, "fullfsync", flush)?;
        let result: String =
            db.query_row(&format!("PRAGMA journal_mode={journal}"), [], |r| r.get(0))?;
        assert_eq!(result, journal);
        db.execute_batch(
            "PRAGMA synchronous=FULL; CREATE TABLE events(k INTEGER PRIMARY KEY, v BLOB NOT NULL);",
        )?;
        assert_eq!(
            db.query_row("PRAGMA synchronous", [], |r| r.get::<_, i32>(0))?,
            2
        );
        assert_eq!(
            db.query_row("PRAGMA fullfsync", [], |r| r.get::<_, bool>(0))?,
            flush
        );
        let mut statement = db.prepare("INSERT INTO events VALUES (?1,?2)")?;
        init = start.elapsed();
        let t = Instant::now();
        for (k, v) in events.iter().enumerate() {
            statement.execute(params![k as i64, v])?; // one autocommit per event
        }
        writes = t.elapsed();
        live = kib(dir);
        if probe {
            let n: i64 =
                Connection::open(&path)?
                    .query_row("SELECT count(*) FROM events", [], |r| r.get(0))?;
            eprintln!("{mode} second connection read {n} rows");
        }
    }
    let total = start.elapsed();
    let closed = kib(dir);
    let read = Instant::now();
    if mode == "redb" {
        let db = Database::open(&path)?;
        let tx = db.begin_read()?;
        let table = tx.open_table(EVENTS)?;
        for (k, v) in events.iter().enumerate() {
            assert_eq!(table.get(k as u64)?.unwrap().value(), v.as_slice());
        }
    } else {
        let db = Connection::open(&path)?;
        let mut statement = db.prepare("SELECT v FROM events WHERE k=?")?;
        for (k, v) in events.iter().enumerate() {
            statement.query_row([k as i64], |r| {
                assert_eq!(r.get_ref(0)?.as_blob().unwrap(), v.as_slice());
                Ok(())
            })?;
        }
    }
    println!(
        "{mode},{},{},{},{},{},{},{live},{closed}",
        events.len() / 2,
        events[1].len() / 1024,
        init.as_micros(),
        writes.as_micros(),
        total.as_micros(),
        read.elapsed().as_micros()
    );
    Ok(())
}

fn main() -> Result<()> {
    eprintln!("SQLite {}", rusqlite::version());
    println!(
        "store,steps,output_kib,setup_us,write_us,total_us,reopen_verify_us,live_kib,closed_kib"
    );
    let dir = std::env::temp_dir().join(format!("weave-study-{}", std::process::id()));
    let mut stores = [
        "sqlite-wal",
        "sqlite-wal-full",
        "redb",
        "sqlite-delete-full",
    ];
    for (steps, size) in [(20, 32), (64, 64)] {
        let mut events = vec![];
        for step in 0..steps {
            events.push(format!(r#"{{"stage":{step},"attempt":1,"state":"intent"}}"#).into_bytes());
            let mut output =
                format!(r#"{{"stage":{step},"attempt":1,"state":"success","output":""#)
                    .into_bytes();
            output.resize(size * 1024 - 2, b'a' + (step % 26) as u8);
            output.extend_from_slice(b"\"}");
            events.push(output);
        }
        for i in 0..9 {
            for store in stores {
                fs::create_dir(&dir)?;
                trial(&dir, store, &events, steps == 20 && i == 0)?;
                fs::remove_dir_all(&dir)?;
            }
            stores.rotate_left(1);
        }
    }
    Ok(())
}
