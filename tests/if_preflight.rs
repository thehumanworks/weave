//! A statically invalid If must stop even unrelated work before dispatch.
use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn invalid_if_prevents_independent_processes_from_starting() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let marker = root.join("started");
    let run = |pointer: &str| {
        let workflow = json!({"version":1,"nodes":[
            {"id":"first","task":{"kind":"shell","command":"echo started > started"}},
            {"id":"source","task":{"kind":"json_input","value":{"ok":false,"name":"private-data"}}},
            {"id":"pick","task":{"kind":"decision","mode":"if","pointer":pointer}}
        ],"edges":[{"from":"source.out","to":"pick.in"}]});
        fs::write(root.join("flow.json"), workflow.to_string()).unwrap();
        Command::new(env!("CARGO_BIN_EXE_weave"))
            .current_dir(root)
            .env_clear()
            .env("HOME", root)
            .env("PATH", "/usr/bin:/bin")
            .env("WEAVE_STATE_DIR", root.join("state"))
            .args(["run", "flow.json", "--json", "-j1"])
            .output()
            .unwrap()
    };
    for pointer in ["/missing", "/name", ""] {
        let result = run(pointer);
        assert!(
            !marker.exists(),
            "unrelated command started for {pointer:?}"
        );
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        let error = report["error"].as_str().unwrap();
        assert!(
            error.contains("pick") && error.contains("source"),
            "{error}"
        );
        assert_eq!(report["nodes"], json!({}));
        assert!(!report.to_string().contains("private-data"));
    }
    let valid = run("/ok");
    assert!(valid.status.success(), "{valid:?}");
    assert_eq!(fs::read_to_string(marker).unwrap(), "started\n");
}
