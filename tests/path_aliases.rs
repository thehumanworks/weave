use std::{fs, os::unix::fs::symlink, path::Path};

use anyhow::Result;
use serde_json::{Value, json};
use weave::{model::Workflow, plan::Plan};

fn graph(value: Value) -> Workflow {
    serde_json::from_value(value).unwrap()
}

fn writers(left: &Path, right: &Path) -> Workflow {
    graph(json!({"version":1,"nodes":[
        {"id":"source","task":{"kind":"text_input","value":"new"}},
        {"id":"first","task":{"kind":"file_output","path":left,"overwrite":true}},
        {"id":"second","task":{"kind":"text_output","path":right,"overwrite":true}}
    ],"edges":[
        {"from":"source.out","to":"first.in"},
        {"from":"first.out","to":"second.in"}
    ]}))
}

#[test]
fn a_trailing_dot_is_a_directory_even_when_path_file_name_strips_it() {
    let bad = writers(Path::new("x/."), Path::new("y"));
    assert!(bad.draft().is_err());
    assert!(bad.validate().is_err());
    assert!(writers(Path::new("x."), Path::new("y")).validate().is_ok());
}

#[test]
fn directories_resolve_before_dot_dot_and_only_at_preflight() -> Result<()> {
    let temp = tempfile::tempdir_in(".")?;
    let dir = temp.path();
    let absolute = dir.canonicalize()?;
    let relative = absolute.strip_prefix(std::env::current_dir()?)?.join("out");
    let plan = writers(&relative, &absolute.join("missing/../out")).validate()?;
    let message = plan.check_files(None, None).unwrap_err().to_string();
    assert!(message.contains("multiple writers"), "{message}");
    assert_eq!(fs::read_dir(dir)?.count(), 0);

    fs::create_dir_all(dir.join("sub/nested"))?;
    symlink("sub/nested", dir.join("alias"))?;
    let via_link = dir.join("alias/../out");
    writers(&relative, &via_link)
        .validate()?
        .check_files(None, None)?;
    let graph = writers(&dir.join("sub/out"), &via_link);
    graph.draft()?;
    let plan = graph.validate()?;
    assert!(plan.check_files(None, None).is_err());
    fs::remove_file(dir.join("alias"))?;
    assert_eq!(plan, graph.validate()?);
    plan.check_files(None, None)?;
    Ok(())
}

#[test]
fn existing_file_identity_and_volume_case_rules() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let out = dir.join("out");
    let upper = dir.join("OUT");
    let plan = writers(&out, &upper).validate()?;
    let conflict_when_missing = plan.check_files(None, None).is_err();
    fs::write(&out, "original")?;
    let same = upper.exists();
    #[cfg(target_os = "macos")]
    assert_eq!(conflict_when_missing, same);
    if !same {
        assert!(!conflict_when_missing);
        fs::write(&upper, "other")?;
    }
    assert_eq!(plan.check_files(None, None).is_err(), same);
    let link = dir.join("other-name");
    fs::hard_link(&out, &link)?;
    assert!(
        writers(&out, &link)
            .validate()?
            .check_files(None, None)
            .is_err()
    );
    Ok(())
}

fn read_write(read: &Path, write: &Path, source: &str) -> Result<Plan> {
    graph(json!({"version":1,"nodes":[
        {"id":"read","task":{"kind":"file_input","path":read}},
        {"id":"data","task":{"kind":"text_input","value":"new"}},
        {"id":"edit","task":{"kind":"shell","command":"cat","inputs":{"src":"text"}}},
        {"id":"save","task":{"kind":"text_output","path":write,"overwrite":true}}
    ],"edges":[
        {"from":source,"to":"edit.src"},
        {"from":"edit.out","to":"save.in"}
    ]}))
    .validate()
}

#[test]
fn readers_need_a_real_dependency_on_the_same_file() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("dest");
    let b = dir.path().join("sub/../dest");
    fs::create_dir(dir.path().join("sub"))?;
    fs::write(&a, "old")?;
    let error = read_write(&a, &b, "data.out")?
        .check_files(None, None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("read") && error.contains("save"), "{error}");
    read_write(&a, &b, "read.out")?.check_files(None, None)?;
    assert_eq!(fs::read_to_string(a)?, "old");
    Ok(())
}

#[test]
fn private_state_and_workflow_are_protected_even_before_creation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    let state = dir.join("state");
    let flow = dir.join("flow.json");
    let output = |path: &Path| {
        read_write(&dir.join("missing-input"), path, "read.out")?
            .check_files(Some(&flow), Some(&state))
    };
    output(&dir.join("state-old/missing-output"))?;
    assert!(output(&dir.join("temp/../flow.json")).is_err());
    assert!(output(&state.join("weave.sqlite3")).is_err());
    assert_eq!(fs::read_dir(dir)?.count(), 0);
    fs::create_dir(&state)?;
    symlink(&state, dir.join("link"))?;
    assert!(output(&dir.join("link/id.media/value")).is_err());
    fs::write(&flow, "{}")?;
    fs::hard_link(&flow, dir.join("another"))?;
    assert!(output(&dir.join("another")).is_err());
    Ok(())
}

#[test]
fn package_gates_order_even_readers_without_direct_input_ports() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("data");
    let state = temp.path().join("state");
    let build = |source: &str| {
        graph(json!({
            "version":1,
            "definitions":{
                "unused":{"kind":"file_input","path":state.join("weave.sqlite3")},
                "inspect":{
                    "inputs":{"trigger":"text"},"output":"both.out",
                    "nodes":[
                        {"id":"read","task":{"kind":"file_input","path":path}},
                        {"id":"both","task":{"kind":"shell","command":"cat","inputs":{"a":"text","b":"text"}}}
                    ],"edges":[
                        {"from":"input.trigger","to":"both.a"},
                        {"from":"read.out","to":"both.b"}
                    ]
                }
            },
            "nodes":[
                {"id":"data","task":{"kind":"text_input","value":"x"}},
                {"id":"save","task":{"kind":"text_output","path":path}},
                {"id":"verify","task":{"use":"inspect"}}
            ],"edges":[
                {"from":"data.out","to":"save.in"},
                {"from":source,"to":"verify.trigger"}
            ]
        }))
    };
    build("save.out")
        .validate()?
        .check_files(None, Some(&state))?;
    let error = build("data.out")
        .validate()?
        .check_files(None, Some(&state))
        .unwrap_err();
    assert!(error.to_string().contains("verify/read"), "{error}");
    Ok(())
}

#[test]
fn readers_can_share_a_file_but_never_open_private_state() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let state = temp.path().join("private");
    let src = state.join("weave.sqlite3");
    let plan = graph(json!({"version":1,"nodes":[
        {"id":"a","task":{"kind":"file_input","path":src}},
        {"id":"b","task":{"kind":"file_input","path":src}}
    ],"edges":[]}))
    .validate()?;
    plan.check_files(Some(&src), Some(&temp.path().join("other")))?;
    assert!(plan.check_files(None, Some(&state)).is_err());
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn composed_and_decomposed_output_names_cannot_race_before_creation() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let composed = temp.path().join("résumé.txt");
    let decomposed = temp.path().join("re\u{301}sume\u{301}.txt");
    let graph = writers(&composed, &decomposed);
    let plan = graph.validate()?;
    plan.check_files(None, None).unwrap_err();
    assert!(!composed.exists() && !decomposed.exists());
    Ok(())
}
