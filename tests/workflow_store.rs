//! Exercise the actual CLI without touching the user's documents or journal.
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::Command,
};

use serde_json::{Value, json};
use tempfile::tempdir;

fn cli(root: &Path, cwd: &Path, args: &[&str], expected: i32) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_weave"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(expected), "{args:?}: {result:?}");
    String::from_utf8(result.stdout).unwrap()
}

#[test]
fn global_workflows_run_here_and_never_shadow_local_files() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let project = root.join("project");
    let other = root.join("other");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&other).unwrap();
    let store = root.join("config/weave/workflows");
    let run = |args: &[&str]| cli(root, &project, args, 0);
    assert_eq!(run(&["list", "--global", "--json"]).trim(), "[]");
    run(&["create", "review.json"]);
    let local = project.join("review.json");
    let before = fs::read(&local).unwrap();
    assert!(!store.exists());
    fs::write(
        project.join("source.json"),
        json!({
            "version":1,"nodes":[{"id":"here","task":{"kind":"shell","command":"pwd"}}],"edges":[]
        })
        .to_string(),
    )
    .unwrap();
    run(&["create", "--global", "review", "--from", "source.json"]);
    run(&["create", "--global", "blank.json"]);
    assert_eq!(
        fs::metadata(&store).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(run(&["list", "--global"]), "blank\nreview\n");
    assert_eq!(
        run(&["list", "--json"]).trim(),
        r#"["review.json","source.json"]"#
    );
    cli(root, &project, &["create", "--global", "review.json"], 2);
    cli(root, &project, &["validate", "review.json"], 2);
    run(&["validate", "--global", "review"]);
    run(&["layout", "--global", "review"]);
    for cwd in [&other, &project] {
        let result: Value = serde_json::from_str(&cli(
            root,
            cwd,
            &["run", "--global", "review.json", "--json"],
            0,
        ))
        .unwrap();
        assert_eq!(
            Path::new(result["nodes"]["here"]["output"].as_str().unwrap().trim()),
            cwd.canonicalize().unwrap()
        );
    }
    cli(root, &other, &["run", "review", "--json"], 2);
    run(&["remove", "--global", "review"]);
    assert!(!store.join("review.json").exists());
    assert_eq!(fs::read(&local).unwrap(), before);
    let runs: Value =
        serde_json::from_str(&run(&["runs", "--global", "review", "--json"])).unwrap();
    assert_eq!(runs.as_array().unwrap().len(), 2);
    run(&["remove", "review.json"]);
    assert!(!local.exists());
    assert_eq!(run(&["list", "--global"]), "blank\n");
}

#[test]
fn names_cannot_escape_and_removal_only_accepts_workflow_documents() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let invoke = |args: &[&str], code| cli(root, root, args, code);
    let store = root.join("config/weave/workflows");
    for name in [
        ".",
        "..",
        "a/../b",
        "a/b",
        "/absolute",
        "a\\b",
        "a\nb",
        ".json",
    ] {
        invoke(&["create", "--global", name], 2);
    }
    assert!(!store.exists());
    invoke(&["create", "local"], 0);
    invoke(&["create", "--global", "a.b"], 0);
    let link = store.join("alias.json");
    symlink(root.join("local"), &link).unwrap();
    fs::write(store.join("other.json"), "{}").unwrap();
    invoke(&["remove", "--global", "alias"], 2);
    invoke(&["remove", "--global", "other"], 2);
    invoke(&["create", "--global", "alias"], 2);
    assert!(link.is_symlink() && root.join("local").is_file());
    assert_eq!(fs::read(store.join("other.json")).unwrap(), b"{}");
    assert_eq!(
        invoke(&["list", "--global", "--json"], 0).trim(),
        r#"["a.b"]"#
    );
    fs::rename(&store, root.join("moved")).unwrap();
    symlink(root.join("moved"), &store).unwrap();
    invoke(&["remove", "--global", "a.b"], 2);
    assert!(root.join("moved/a.b.json").is_file());
}

#[test]
fn relative_config_home_uses_home_and_local_commands_do_not_need_either() {
    let dir = tempdir().unwrap();
    for global in [false, true] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_weave"));
        cmd.current_dir(dir.path()).env_clear().arg("create");
        if global {
            cmd.env("HOME", dir.path())
                .env("XDG_CONFIG_HOME", "relative")
                .arg("--global");
        }
        let result = cmd.arg("same.json").output().unwrap();
        assert!(result.status.success(), "{result:?}");
    }
    assert!(dir.path().join("same.json").is_file());
    assert!(
        dir.path()
            .join(".config/weave/workflows/same.json")
            .is_file()
    );
    assert!(!dir.path().join("relative").exists());
}
