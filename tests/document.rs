use std::fs::{self, File, Permissions};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::sync::Barrier;
use std::thread;

use anyhow::Result;
use tempfile::tempdir;
use weave::document::{Document, encode, parse};
use weave::model::Workflow;

const DRAFT: &[u8] = br#"{"version":1,"nodes":[{"id":"review","task":{
    "kind":"shell","command":"cat","inputs":{"diff":"text"}
}}],"edges":[]}"#;

#[test]
fn reject_positional_structs_and_enum_objects() {
    let invalid = [
        r#"{"version":1,"nodes":[{"id":"a","task":{"kind":0,"command":"true"}}],"edges":[]}"#,
        r#"{"version":2,"nodes":[],"edges":[]}"#,
        r#"{"version":1,"nodes":[{"id":"a","task":{"kind":"shell","command":"true","inputs":{"a":"text","\u0061":"json"}}}],"edges":[]}"#,
        r#"{"version":1,"nodes":[{"id":"a","task":{"kind":2,"prompt":"test"}}],"edges":[]}"#,
        r#"{"version":1,"nodes":[],"edges":[],"definitions":{"x":{"kind":3,"prompt":"test"}}}"#,
        r#"{"version":1,"nodes":[{"id":"a","task":{"kind":"shell","command":"cat","inputs":{"kind":{"text":{}}}}}],"edges":[]}"#,
        r#"[null,1,[{"id":"a","task":{"kind":"shell","command":"true"}}],[]]"#,
        r#"{"version":1,"nodes":[["a",{"use":"p"}]],"edges":[]}"#,
        r#"{"version":1,"nodes":[{"id":"a","task":{"use":"p"},"position":[1,2]}],"edges":[]}"#,
        r#"{"version":1,"nodes":[],"edges":[["a.out","b.in"]]}"#,
        r#"{"version":1,"nodes":[{"id":"a","task":["p"]}],"edges":[]}"#,
        r#"{"version":1,"nodes":[],"edges":[],"definitions":{"p":[{},[],[],"n.out"]}}"#,
        r#"{"version":1,"nodes":[{"id":"a","task":{"kind":"shell","command":"true","output":{"text":null}}}],"edges":[]}"#,
        r#"{"version":1,"nodes":[{"id":"a","task":{"kind":"shell","command":"true","inputs":{"p":{"json":null}}}}],"edges":[]}"#,
        r#"{"version":1,"nodes":[{"id":"a","task":{"use":"p","extra":true}}],"edges":[]}"#,
        r#"{"version":1,"nodes":[{"id":"a","task":{"kind":"shell","command":"true","extra":true}}],"edges":[]}"#,
    ];
    for input in invalid {
        assert!(
            serde_json::from_str::<Workflow>(input).is_err(),
            "direct deserialization accepted {input}"
        );
        assert!(
            parse(input.as_bytes()).is_err(),
            "unexpectedly accepted {input}"
        );
    }
}

#[test]
fn allow_optional_nulls_and_field_names_as_map_keys() -> Result<()> {
    let input = br#"{"version":1,"$schema":null,
        "nodes":[{"id":"a","position":null,"task":{"kind":"codex","prompt":"test",
            "model":null,"timeout_ms":null,"inputs":{"nodes":"json","edges":"text"}}}],
        "edges":[],"definitions":{"nodes":{"inputs":{},"nodes":[],"edges":[],"output":"n.out"}}}"#;
    let workflow = parse(input)?;
    assert_eq!(serde_json::from_slice::<Workflow>(input)?, workflow);
    let value = serde_json::to_value(&workflow)?;
    assert_eq!(serde_json::from_value::<Workflow>(value)?, workflow);
    assert_eq!(parse(&encode(&workflow)?)?, workflow);
    Ok(())
}

#[test]
fn open_preserves_unplaced_unwired_draft_and_save_replaces_atomically() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("flow.json");
    fs::write(&path, DRAFT)?;
    fs::set_permissions(&path, Permissions::from_mode(0o640))?;
    let original = File::open(&path)?;
    let mut doc = Document::open(&path)?;
    assert!(doc.is_published());
    assert_eq!(doc.path(), path);
    assert_eq!(doc.workflow.nodes[0].position, None);
    assert_eq!(fs::read(&path)?, DRAFT);
    doc.save()?;
    assert_eq!(std::io::read_to_string(original)?.as_bytes(), DRAFT);
    assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o640);
    let pretty = fs::read(&path)?;
    assert!(pretty.ends_with(b"}\n"));
    assert_eq!(parse(&pretty)?, doc.workflow);
    doc.save()?;
    assert_eq!(fs::read(&path)?, pretty);
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn reject_lossy_inputs_and_oversize_writes() -> Result<()> {
    let duplicate = String::from_utf8(DRAFT.to_vec())?
        .replace(r#""diff":"text""#, r#""diff":"text","d\u0069ff":"json""#);
    assert!(
        parse(duplicate.as_bytes())
            .unwrap_err()
            .to_string()
            .contains("duplicate key")
    );
    assert!(parse(br#"{"version":1,"nodes":[],"edges":[],"extra":0}"#).is_err());
    assert!(parse(br#"{"version":2,"nodes":[],"edges":[]}"#).is_err());
    assert!(parse(br#"{"version":1,"nodes":[],"edges":[]} {}"#).is_err());

    let dir = tempdir()?;
    let path = dir.path().join("flow.json");
    fs::write(&path, DRAFT)?;
    let mut doc = Document::open(&path)?;
    doc.workflow.schema = Some("x".repeat(8 * 1024 * 1024));
    assert!(doc.save().is_err());
    assert_eq!(fs::read(&path)?, DRAFT);
    File::create(&path)?.set_len(8 * 1024 * 1024 + 1)?;
    let error = Document::open(&path).unwrap_err();
    assert!(format!("{error:#}").contains("8 MiB"));
    Ok(())
}

#[test]
fn conflicts_preserve_disk_and_draft_even_on_reformat_delete_or_symlink_swap() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("flow.json");
    assert!(Document::open(&path).is_err());
    let mut doc = Document::create(&path, Workflow::default());
    assert!(!path.exists());
    assert!(!doc.is_published());
    doc.save()?;
    assert!(doc.is_published());
    let original = fs::read(&path)?;
    let mut other = Document::create(&path, parse(DRAFT)?);
    assert!(other.save().is_err());
    assert!(!other.is_published());
    assert_eq!(fs::read(&path)?, original);

    doc.workflow = parse(DRAFT)?;
    let compact = serde_json::to_vec(&Workflow::default())?;
    fs::write(&path, &compact)?;
    assert!(doc.save().is_err());
    assert_eq!(fs::read(&path)?, compact);
    fs::remove_file(&path)?;
    assert!(doc.save().is_err());
    assert!(!path.exists());
    let target = dir.path().join("target");
    fs::write(&target, &original)?;
    symlink(&target, &path)?;
    assert!(Document::open(&path).is_err());
    assert!(doc.save().is_err());
    assert!(path.is_symlink());
    assert_eq!(fs::read(&target)?, original);
    assert_eq!(doc.workflow, parse(DRAFT)?);
    Ok(())
}

#[test]
fn failed_write_leaves_original_and_can_be_retried() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("flow.json");
    fs::write(&path, DRAFT)?;
    let mut doc = Document::open(&path)?;
    doc.workflow.nodes[0].id = "changed".into();

    fs::set_permissions(dir.path(), Permissions::from_mode(0o500))?;
    // Privileged test processes can still create files in a read-only directory.
    let read_only = tempfile::tempfile_in(dir.path()).is_err();
    let result = doc.save();
    fs::set_permissions(dir.path(), Permissions::from_mode(0o700))?;
    if read_only {
        assert!(result.is_err());
        assert_eq!(fs::read(&path)?, DRAFT);
        doc.save()?;
    } else {
        result?;
    }
    assert_eq!(Document::open(&path)?.workflow.nodes[0].id, "changed");
    Ok(())
}

#[test]
fn simultaneous_writers_from_one_revision_have_one_winner() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("flow.json");
    fs::write(&path, DRAFT)?;
    let docs = (0..8)
        .map(|_| Document::open(&path))
        .collect::<Result<Vec<_>>>()?;
    let start = Barrier::new(docs.len());
    let writer = |(i, mut doc): (usize, Document)| {
        doc.workflow.nodes[0].id = format!("review_{i}");
        start.wait();
        match doc.save() {
            Ok(()) => Some(doc.workflow),
            Err(e) => {
                assert!(format!("{e:#}").contains("save conflict"));
                None
            }
        }
    };
    let winners = thread::scope(|s| {
        let jobs: Vec<_> = docs
            .into_iter()
            .enumerate()
            .map(|pair| s.spawn(move || writer(pair)))
            .collect();
        jobs.into_iter()
            .filter_map(|j| j.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(winners.len(), 1);
    assert_eq!(fs::read(&path)?, encode(&winners[0])?);
    Ok(())
}

#[test]
fn compact_workflow_near_limit_can_still_roundtrip() -> Result<()> {
    let mut graph = parse(DRAFT)?;
    graph.schema = Some(String::new());
    let budget = 8 * 1024 * 1024 - serde_json::to_vec(&graph)?.len();
    graph.schema = Some("x".repeat(budget));
    let bytes = encode(&graph)?;
    assert!(bytes.len() <= 8 * 1024 * 1024);
    assert_eq!(parse(&bytes)?, graph);
    Ok(())
}

#[test]
fn invalid_graph_never_replaces_a_reopenable_draft() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("review.json");
    let before = include_bytes!("../examples/review.json");
    fs::write(&path, before)?;
    let mut doc = Document::open(&path)?;
    doc.workflow.edges.push(doc.workflow.edges[0].clone());
    assert!(doc.save().is_err());
    assert_eq!(fs::read(&path)?, before);
    assert_eq!(doc.workflow.edges.len(), 5);
    doc.workflow.edges.pop();
    // An intentional hole can still be saved, opened, wired and run later.
    doc.workflow.edges.pop();
    doc.save()?;
    assert_eq!(
        Document::open(&path)?.workflow.draft()?.missing,
        ["pi.codex"]
    );
    Ok(())
}

#[test]
fn layout_cli_fills_only_absent_positions_then_leaves_the_file_untouched() -> Result<()> {
    let dir = tempdir()?;
    for entry in fs::read_dir("examples")? {
        let entry = entry?;
        if entry.path().extension().is_none_or(|x| x != "json") {
            continue;
        }
        let path = dir.path().join(entry.file_name());
        fs::copy(entry.path(), &path)?;
        let mut original = Document::open(&path)?.workflow;
        let layout = || {
            std::process::Command::new(env!("CARGO_BIN_EXE_weave"))
                .arg("layout")
                .arg(&path)
                .status()
        };
        assert!(layout()?.success());
        let saved = fs::read(&path)?;
        let placed = parse(&saved)?;
        for (before, after) in original.nodes.iter_mut().zip(&placed.nodes) {
            before
                .position
                .get_or_insert(after.position.expect("placed"));
        }
        assert_eq!(placed, original);
        assert!(layout()?.success());
        assert_eq!(saved, fs::read(&path)?);
    }
    Ok(())
}

#[test]
fn a_maximum_sized_compact_file_may_omit_default_types() -> Result<()> {
    let raw = concat!(
        r#"{"version":1,"nodes":[{"id":"x","task":{"kind":"shell","command":"echo hello"}},"#,
        r#"{"id":"src","task":{"kind":"file_input","path":"in"}},"#,
        r#"{"id":"dst","task":{"kind":"file_output","path":"out"}}],"#,
        r#""edges":[{"from":"src.out","to":"dst.in"}],"$schema":""}"#,
    );
    let input = raw.replace(
        r#""$schema":"""#,
        &format!(r#""$schema":"{}""#, "x".repeat(8 * 1024 * 1024 - raw.len())),
    );
    let workflow = parse(input.as_bytes())?;
    workflow.validate()?;
    assert_eq!(parse(&encode(&workflow)?)?, workflow);
    Ok(())
}
