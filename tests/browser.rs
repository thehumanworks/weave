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
