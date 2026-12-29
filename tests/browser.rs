use std::{
    fs,
    os::unix::fs::{MetadataExt, symlink},
    sync::Barrier,
    thread,
};

use anyhow::Result;
use tempfile::{tempdir, tempdir_in};
use weave::{document::Document, model::Workflow};

const SOURCE: &[u8] = br#"{"version":1,"nodes":[],"edges":[]}"#;

#[test]
fn rename_keeps_original_and_unsaved_changes_separate() -> Result<()> {
    let root = tempdir()?;
    let alias = root.path().join("alias");
    symlink(root.path(), &alias)?;
    let old = root.path().join("source");
    let new = alias.join("renamed 🌱");
    fs::write(&old, SOURCE)?;
    let inode = fs::metadata(&old)?.ino();
    let mut doc = Document::open(&old)?;
    doc.workflow.schema = Some("edited".into());
    doc.rename_to(&new)?;
    assert_eq!(doc.path(), new);
    assert_eq!(fs::metadata(&new)?.ino(), inode);
    assert_eq!(fs::read(&new)?, SOURCE);
    assert!(!old.exists());
    assert_eq!(doc.workflow.schema.as_deref(), Some("edited"));
    doc.save()?;
    assert_eq!(Document::open(&new)?.workflow, doc.workflow);
    doc.delete()?;
    assert!(!new.exists() && !doc.is_published());
    assert_eq!(doc.workflow, Workflow::default());
    assert!(doc.rename_to(&old).is_err());
    assert!(doc.delete().is_err());
    Ok(())
}

#[test]
fn stale_source_survives_rename_and_delete_and_copy_rescues_the_draft() -> Result<()> {
    let root = tempdir()?;
    let old = root.path().join("old");
    let new = root.path().join("new");
    fs::write(&old, SOURCE)?;
    let mut doc = Document::open(&old)?;
    doc.workflow.schema = Some("draft".into());
    let draft = doc.workflow.clone();
    for replacement in [
        Some([SOURCE, b"\n"].concat()),
        Some(b"invalid".to_vec()),
        None,
    ] {
        if let Some(bytes) = &replacement {
            fs::write(&old, bytes)?;
        } else {
            fs::remove_file(&old)?;
        }
        assert!(doc.rename_to(&new).is_err());
        assert!(doc.delete().is_err());
        assert_eq!(doc.path(), old);
        assert_eq!(doc.workflow, draft);
        assert_eq!(fs::read(&old).ok(), replacement);
        assert!(!new.exists());
    }
    fs::write(&old, "external")?;
    Document::create(&new, doc.workflow.clone()).save()?;
    assert_eq!(Document::open(&new)?.workflow, draft);
    assert_eq!(fs::read(&old)?, b"external");
    Ok(())
}

#[test]
fn rename_never_replaces_an_existing_destination_or_follows_a_link() -> Result<()> {
    let root = tempdir()?;
    let old = root.path().join("old");
    let new = root.path().join("new");
    let link = root.path().join("link");
    let alias = root.path().join("alias");
    fs::write(&old, SOURCE)?;
    fs::write(&new, SOURCE)?;
    fs::hard_link(&old, &alias)?;
    symlink(root.path().join("absent"), &link)?;
    let mut doc = Document::open(&old)?;
    for dest in [
        &old,
        &new,
        &link,
        &alias,
        root.path(),
        &root.path().join("absent/"),
    ] {
        assert!(doc.rename_to(dest).is_err(), "{dest:?}");
        assert_eq!(doc.path(), old);
        assert_eq!(fs::read(&old)?, SOURCE);
    }
    assert_eq!(fs::read(&new)?, SOURCE);
    assert!(link.is_symlink());
    fs::remove_file(&old)?;
    symlink(&new, &old)?;
    assert!(doc.delete().is_err());
    assert!(doc.rename_to(&root.path().join("other")).is_err());
    assert!(old.is_symlink());
    assert_eq!(fs::read(&new)?, SOURCE);
    Ok(())
}

#[test]
fn racing_save_rename_and_delete_can_publish_only_one_change() -> Result<()> {
    let root = tempdir()?;
    let old = root.path().join("old");
    let other = tempdir_in(root.path())?;
    let new = other.path().join("new");
    fs::write(&old, SOURCE)?;
    let mut save = Document::open(&old)?;
    let mut rename = Document::open(&old)?;
    let mut delete = Document::open(&old)?;
    save.workflow.schema = Some("peer".into());
    let start = Barrier::new(3);
    let results = thread::scope(|scope| {
        let a = scope.spawn(|| {
            start.wait();
            save.save()
        });
        let b = scope.spawn(|| {
            start.wait();
            rename.rename_to(&new)
        });
        let c = scope.spawn(|| {
            start.wait();
            delete.delete()
        });
        [a, b, c].map(|job| job.join().unwrap().is_ok())
    });
    match results {
        [true, false, false] => {
            assert!(!new.exists());
            assert_eq!(Document::open(&old)?.workflow, save.workflow);
        }
        [false, true, false] => {
            assert!(!old.exists());
            assert_eq!(fs::read(&new)?, SOURCE);
        }
        [false, false, true] => assert!(!old.exists() && !new.exists()),
        _ => panic!("unexpected commits {results:?}"),
    }
    Ok(())
}

// Give the public API its own process environment, without changing global
// variables in a multi-threaded test or touching the developer's actual state.
#[test]
fn recent_files_are_private_bounded_and_independent() -> Result<()> {
    use std::{
        ffi::OsString,
        os::unix::{ffi::OsStringExt, fs::PermissionsExt},
        path::Path,
        process::Command,
    };
    use weave::recent;

    if std::env::var_os("WEAVE_RECENT_TEST").is_none() {
        let temp = tempdir()?;
        let child = Command::new(std::env::current_exe()?)
            .current_dir(temp.path())
            .env("WEAVE_RECENT_TEST", "1")
            .env("WEAVE_STATE_DIR", "private/state/")
            .args([
                "--exact",
                "recent_files_are_private_bounded_and_independent",
                "--nocapture",
            ])
            .status()?;
        assert!(child.success());
        return Ok(());
    }
    let root = std::env::current_dir()?.canonicalize()?;
    assert_eq!(std::env::var("WEAVE_STATE_DIR")?, "private/state/");
    assert_eq!(fs::read_dir(&root)?.count(), 0);
    let state = root.join("private/state");
    let cache = state.join("recent.json");
    let journal = state.join("weave.sqlite3");
    let start = Barrier::new(8);
    thread::scope(|scope| {
        for i in 0..8 {
            let start = &start;
            scope.spawn(move || {
                start.wait();
                recent::record(Path::new(&format!("flow-{i}")), None).unwrap()
            });
        }
    });
    let mut entries = recent::list()?;
    entries.sort();
    assert_eq!(
        entries,
        (0..8)
            .map(|i| root.join(format!("flow-{i}")))
            .collect::<Vec<_>>()
    );
    assert_eq!(state.metadata()?.mode() & 0o777, 0o700);
    assert_eq!(cache.metadata()?.mode() & 0o777, 0o600);
    assert_eq!(fs::read_dir(&state)?.count(), 1);
    assert!(!journal.exists());
    fs::write(&journal, b"incompatible")?;
    let old = Path::new("flow-6");
    let new = root.join(OsString::from_vec(b"new-\xff".to_vec()));
    recent::record(old, None)?;
    recent::record(&root.join(old), None)?;
    assert_eq!(recent::list()?[0], root.join(old));
    recent::record(&new, Some(old))?;
    let paths = recent::list()?;
    assert_eq!(paths.len(), 8);
    assert_eq!(paths[0], new);
    assert!(!paths.contains(&root.join(old)));
    assert!(Document::open(&new).is_err());
    assert!(!new.exists());
    recent::remove(&new)?;
    assert!(!recent::list()?.contains(&new));

    for i in 0..34 {
        recent::record(Path::new(&format!("flow-{i}")), None)?;
    }
    let paths = recent::list()?;
    assert_eq!(paths.len(), 32);
    assert_eq!(paths[0], root.join("flow-33"));
    assert_eq!(paths[31], root.join("flow-2"));
    assert_eq!(fs::read(&journal)?, b"incompatible");

    let mut doc = Document::create(old, Workflow::default());
    doc.save()?;
    assert!(doc.rename_to(&state.join("other")).is_err());
    assert!(
        Document::create(&state.join("new"), Workflow::default())
            .save()
            .is_err()
    );
    assert_eq!(Document::open(old)?.workflow, doc.workflow);

    let owner = fs::File::open(&state)?;
    owner.lock()?;
    assert!(recent::record(old, None).is_err());
    drop(owner);
    assert_eq!(recent::list()?, paths);

    let backup = root.join("backup");
    fs::rename(&cache, &backup)?;
    let before = fs::read(&backup)?;
    symlink(&backup, &cache)?;
    assert!(recent::record(old, None).is_err());
    assert!(cache.is_symlink());
    fs::remove_file(&cache)?;
    fs::hard_link(&backup, &cache)?;
    assert!(recent::remove(old).is_err());
    assert_eq!(fs::read(&backup)?, before);
    fs::remove_file(&cache)?;
    fs::rename(&backup, &cache)?;
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o644))?;
    assert!(recent::list().is_err());
    assert!(recent::record(old, None).is_err());
    assert_eq!(fs::read(&cache)?, before);
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o600))?;
    for bad in [
        b"invalid".as_slice(),
        b"[]",
        b"[[]]",
        br#"{"weave_recent_v1":["relative"]}"#,
    ] {
        fs::write(&cache, bad)?;
        assert!(recent::record(old, None).is_err());
        assert_eq!(fs::read(&cache)?, bad);
    }

    fs::rename(&state, &backup)?;
    symlink(&backup, &state)?;
    assert!(recent::list().is_err());
    assert!(recent::record(old, None).is_err());
    doc.save()?;
    doc.delete()?;
    Ok(())
}

#[test]
fn run_source_and_snapshot_survive_rename_and_delete() -> Result<()> {
    let root = tempdir()?;
    let state = root.path().join("state");
    let old = root.path().join("original");
    let new = root.path().join("renamed");
    fs::write(&old, include_bytes!("../examples/local.json"))?;
    let cli = |args: &[&str]| -> Result<serde_json::Value> {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_weave"))
            .current_dir(root.path())
            .env("WEAVE_STATE_DIR", &state)
            .args(args)
            .arg("--json")
            .output()?;
        assert!(output.status.success(), "{args:?} {output:?}");
        Ok(serde_json::from_slice(&output.stdout)?)
    };
    let run = cli(&["run", "original"])?;
    let id = run["run_id"].as_str().unwrap();
    let saved = cli(&["runs", "original"])?;
    assert_eq!(saved[0]["run_id"], id);
    let mut doc = Document::open(&old)?;
    doc.rename_to(&new)?;
    assert_eq!(cli(&["runs", "renamed"])?, serde_json::json!([]));
    doc.delete()?;
    assert_eq!(cli(&["runs"])?, saved);
    assert_eq!(cli(&["runs", "original"])?, saved);
    assert_eq!(cli(&["show", id])?["nodes"], run["nodes"]);
    assert!(!state.join("recent.json").exists());
    Ok(())
}
