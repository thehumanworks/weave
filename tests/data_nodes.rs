// End-to-end checks with a fresh process for each command and retry.
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use serde_json::{Value, json};

fn flow(dir: &Path, graph: Value) {
    fs::write(dir.join("flow.json"), graph.to_string()).unwrap();
}

fn cli(dir: &Path, args: &[&str], code: i32) -> Output {
    let output = Command::new(env!("CARGO_BIN_EXE_weave"))
        .current_dir(dir)
        .env("WEAVE_STATE_DIR", dir.join("state"))
        // Invalid agent wiring must never reach a real provider, even on regression.
        .env("PATH", "/bin:/usr/bin")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
    output
}

fn report(dir: &Path, args: &[&str], code: i32) -> Value {
    let mut args = args.to_vec();
    args.push("--json");
    serde_json::from_slice(&cli(dir, &args, code).stdout).unwrap()
}

#[test]
fn literal_text_survives_a_writer_and_piped_stdout() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let payload = " $(touch injected) 雪\0\n{{data.out}}\n\n";
    flow(
        dir,
        json!({"version":1,"nodes":[
            {"id":"data","task":{"kind":"text_input","value":payload}},
            {"id":"save","task":{"kind":"file_output","path":"a file","format":"text"}},
            {"id":"emit","task":{"kind":"text_output"}}
        ],"edges":[
            {"from":"data.out","to":"save.in"},
            {"from":"save.out","to":"emit.in"}
        ]}),
    );
    let output = cli(dir, &["run", "flow.json"], 0);
    assert_eq!(output.stdout, payload.as_bytes());
    assert_eq!(fs::read(dir.join("a file")).unwrap(), payload.as_bytes());
    assert!(!dir.join("injected").exists());
}

#[test]
fn inline_json_keeps_its_number_spelling_through_layout_and_piped_stdout() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    // Pass the literal directly. A serde_json::Value round-trip here would round the ID.
    let payload = r#"{"id":123456789012345678901234567890,"kind":["{{data.out}}",1.20e+3]}"#;
    let graph = r#"{"version":1,"nodes":[
        {"id":"data","task":{"kind":"json_input","value":PAYLOAD}},
        {"id":"emit","task":{"kind":"json_output"}}
    ],"edges":[{"from":"data.out","to":"emit.in"}]}"#;
    fs::write(dir.join("flow.json"), graph.replace("PAYLOAD", payload)).unwrap();
    cli(dir, &["layout", "flow.json"], 0);
    let output = cli(dir, &["run", "flow.json"], 0);
    assert_eq!(output.stdout, payload.as_bytes());
}

#[test]
fn invalid_file_inputs_block_publication_and_retry_reads_fixed_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    for (format, invalid, valid) in [
        ("text", b"\xff".as_slice(), "雪\n\n"),
        ("json", b"{", " { \"n\": 123456789012345678901234567890 }\n"),
    ] {
        flow(
            dir,
            json!({"version":1,"nodes":[
                {"id":"data","task":{"kind":"file_input","path":"source","format":format}},
                {"id":"save","task":{"kind":format!("{format}_output"),"path":"published","overwrite":true}}
            ],"edges":[{"from":"data.out","to":"save.in"}]}),
        );
        fs::write(dir.join("source"), invalid).unwrap();
        fs::write(dir.join("published"), "old").unwrap();
        let failed = report(dir, &["run", "flow.json"], 1);
        assert_eq!(failed["nodes"]["data"]["status"], "failed");
        assert_eq!(failed["nodes"]["save"]["status"], "blocked");
        assert_eq!(fs::read(dir.join("published")).unwrap(), b"old");
        fs::write(dir.join("source"), valid).unwrap();
        let done = report(dir, &["retry", failed["run_id"].as_str().unwrap()], 0);
        assert_eq!(done["nodes"]["save"]["output"], valid);
        assert_eq!(fs::read(dir.join("published")).unwrap(), valid.as_bytes());
    }
}

#[test]
fn writers_require_opt_in_to_replace_an_existing_file() {
    for (source, task) in [
        (
            json!({"kind":"text_input","value":"new"}),
            json!({"kind":"text_output","path":"dest"}),
        ),
        (
            json!({"kind":"json_input","value":{}}),
            json!({"kind":"json_output","path":"dest"}),
        ),
        (
            json!({"kind":"text_input","value":"new"}),
            json!({"kind":"file_output","format":"text","path":"dest"}),
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let format = if task["kind"] == "json_output" {
            "json"
        } else {
            "text"
        };
        flow(
            dir,
            json!({"version":1,"nodes":[
                {"id":"source","task":source},
                {"id":"save","task":task},
                {"id":"after","task":{"kind":"shell","inputs":{"value":format},"command":"touch after"}}
            ],"edges":[
                {"from":"source.out","to":"save.in"},
                {"from":"save.out","to":"after.value"}
            ]}),
        );
        fs::write(dir.join("dest"), "old").unwrap();
        let failed = report(dir, &["run", "flow.json"], 1);
        assert_eq!(failed["nodes"]["save"]["status"], "failed");
        assert_eq!(failed["nodes"]["after"]["status"], "blocked");
        assert_eq!(fs::read(dir.join("dest")).unwrap(), b"old");
        assert!(!dir.join("after").exists());
    }
}

fn media() -> Vec<u8> {
    let mut data = b"private-marker\x1b[2J\0\xff".to_vec();
    data.extend((0..=u8::MAX).cycle().take(1024 * 1024));
    data
}

#[test]
fn ephemeral_media_streams_through_shell_and_fans_out_without_a_preview() {
    let payload = media();
    for format in ["image", "audio", "video"] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        flow(
            dir,
            json!({"version":1,"nodes":[
                {"id":"data","task":{"kind":"file_input","path":"source","format":format}},
                {"id":"copy","task":{"kind":"shell","command":"cat","inputs":{"src":format},"output":format}},
                {"id":"save","task":{"kind":"file_output","format":format,"path":"dest"}},
                {"id":"tee","task":{"kind":"shell","inputs":{"local":format},"template":true,"command":"{{local.out}} > second"}}
            ],"edges":[
                {"from":"data.out","to":"copy.src"},
                {"from":"copy.out","to":"save.in"},
                {"from":"copy.out","to":"tee.local"}
            ]}),
        );
        cli(dir, &["validate", "flow.json"], 0); // Source need not exist yet.
        fs::write(dir.join("source"), &payload).unwrap();
        let output = cli(dir, &["run", "flow.json", "--ephemeral"], 0);
        for bytes in [output.stdout, output.stderr] {
            assert!(bytes.len() < 4096);
            assert!(
                !std::str::from_utf8(&bytes)
                    .unwrap()
                    .contains("private-marker")
            );
        }
        for path in ["dest", "second"] {
            assert!(
                fs::read(dir.join(path)).unwrap() == payload,
                "{format}: {path}"
            );
        }
        assert!(!dir.join("state").exists());
    }
}

#[test]
fn retry_uses_committed_media_after_removal_and_all_reads_a_fresh_source() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let old = media();
    fs::write(dir.join("source"), &old).unwrap();
    flow(
        dir,
        json!({"version":1,"nodes":[
            {"id":"data","task":{"kind":"file_input","path":"source","format":"video"}},
            {"id":"copy","task":{"kind":"shell","command":"cat","inputs":{"src":"video"},"output":"video"}},
            {"id":"direct","task":{"kind":"file_output","format":"video","path":"out/direct","overwrite":true}},
            {"id":"save","task":{"kind":"file_output","format":"video","path":"out/video","overwrite":true}}
        ],"edges":[
            {"from":"data.out","to":"copy.src"},
            {"from":"data.out","to":"direct.in"},
            {"from":"copy.out","to":"save.in"}
        ]}),
    );
    let failed = report(dir, &["run", "flow.json"], 1);
    let id = failed["run_id"].as_str().unwrap();
    assert_eq!(failed["nodes"]["save"]["status"], "failed");
    fs::remove_file(dir.join("source")).unwrap();
    fs::create_dir(dir.join("out")).unwrap();
    let done = report(dir, &["retry", id], 0);
    for node in ["data", "copy", "direct", "save"] {
        let output = &done["nodes"][node]["output"];
        assert_eq!(output["format"], "video");
        assert_eq!(output["bytes"], old.len());
    }
    assert_eq!(done["nodes"]["copy"]["attempt"], 1);
    for path in ["out/direct", "out/video"] {
        assert!(fs::read(dir.join(path)).unwrap() == old, "{path}");
    }
    fs::write(dir.join("source"), b"new\xff").unwrap();
    let fresh = report(dir, &["retry", id, "--all"], 0);
    assert_ne!(fresh["run_id"], id);
    for path in ["out/direct", "out/video"] {
        assert_eq!(fs::read(dir.join(path)).unwrap(), b"new\xff");
    }
}

#[test]
fn invalid_connections_prevent_independent_side_effects() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("source"), b"\xff").unwrap();
    let wire = json!({"from":"data.out","to":"sink.in"});
    let label = json!({"from":"label.out","to":"sink.label"});
    let writer = json!({"kind":"file_output","format":"image","path":"dest"});
    let graph = |task: &Value, edges: Value| {
        json!({"version":1,"nodes":[
        {"id":"alarm","task":{"kind":"shell","command":"touch alarm"}},
        {"id":"data","task":{"kind":"file_input","path":"source","format":"image"}},
        {"id":"label","task":{"kind":"text_input","value":"label"}},
        {"id":"sink","task":task}
    ],"edges":edges})
    };
    flow(dir, graph(&writer, json!([wire])));
    cli(dir, &["validate", "flow.json"], 0);
    for (task, edges) in [
        (writer, json!([])),
        (json!({"kind":"text_output"}), json!([wire])),
        (
            json!({"kind":"file_output","format":"audio","path":"dest"}),
            json!([wire]),
        ),
        (
            json!({"kind":"text_input","value":"no ports"}),
            json!([wire]),
        ),
        (
            json!({"kind":"claude","prompt":"describe","inputs":{"in":"image"}}),
            json!([wire]),
        ),
        (
            json!({"kind":"shell","command":"cat","inputs":{"in":"image","label":"text"}}),
            json!([wire, label]),
        ),
    ] {
        flow(dir, graph(&task, edges));
        let failed = report(dir, &["run", "flow.json"], 2);
        assert_eq!(failed["nodes"], json!({}), "{task}");
        assert!(!dir.join("alarm").exists(), "{task}");
    }
}

#[test]
fn a_rolled_back_result_is_not_sent_to_the_next_pipeline_stage() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    flow(
        dir,
        json!({"version":1,"on_failure":"rollback","nodes":[
        {"id":"msg","task":{"kind":"text_input","value":"stale"}},
        {"id":"save","task":{"kind":"text_output","path":"out","compensate":"cat > undo && rm out"}},
        {"id":"fail","task":{"kind":"shell","command":"exit 1"}}
    ],"edges":[{"from":"msg.out","to":"save.in"}]}),
    );
    let failed = cli(dir, &["run", "flow.json"], 1);
    assert!(failed.stdout.is_empty());
    assert_eq!(fs::read(dir.join("undo")).unwrap(), b"stale");
    assert!(!dir.join("out").exists());
}

#[test]
fn damaged_media_prevents_retry_before_new_effects_but_not_a_fresh_run() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("clip"), b"abcd").unwrap();
    flow(
        dir,
        json!({"version":1,"nodes":[
        {"id":"source","task":{"kind":"file_input","path":"clip","format":"video"}},
        {"id":"sink","task":{"kind":"shell","command":"echo ran >> attempts && cat > out/dest","inputs":{"movie":"video"}}}
    ],"edges":[{"from":"source.out","to":"sink.movie"}]}),
    );
    let failed = report(dir, &["run", "flow.json"], 1);
    let id = failed["run_id"].as_str().unwrap();
    let media = dir.join("state").join(format!("{id}.media"));
    let retained = media.join(failed["nodes"]["source"]["output"]["id"].as_str().unwrap());
    fs::remove_file(&retained).unwrap();
    fs::write(&retained, b"evil").unwrap();
    fs::set_permissions(&retained, fs::Permissions::from_mode(0o400)).unwrap();
    fs::create_dir(dir.join("out")).unwrap();
    let error = report(dir, &["retry", id], 2);
    assert!(
        error["error"].as_str().unwrap().contains("checksum"),
        "{error}"
    );
    assert_eq!(
        report(dir, &["show", id], 0)["revision"],
        failed["revision"]
    );
    assert_eq!(fs::read(dir.join("attempts")).unwrap(), b"ran\n");
    fs::remove_file(&retained).unwrap();
    report(dir, &["retry", id], 2);
    report(dir, &["retry", id, "--all"], 0);
    assert_eq!(fs::read(dir.join("out/dest")).unwrap(), b"abcd");
    report(dir, &["forget", id], 0);
    assert!(!media.exists());
}

#[test]
fn file_aliases_are_rejected_before_processes_or_new_journal_intents() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("child")).unwrap();
    symlink(dir.join("child"), dir.join("alias")).unwrap();
    for path in ["alias/../flow.json", "alias/../state/weave.sqlite3"] {
        flow(
            dir,
            json!({"version":1,"nodes":[
            {"id":"first","task":{"kind":"shell","command":"touch sentinel; printf output"}},
            {"id":"dest","task":{"kind":"text_output","path":path,"overwrite":true}}
        ],"edges":[{"from":"first.out","to":"dest.in"}]}),
        );
        let original = fs::read(dir.join("flow.json")).unwrap();
        cli(dir, &["validate", "flow.json"], 2);
        report(dir, &["run", "flow.json", "--ephemeral"], 2);
        report(dir, &["run", "flow.json"], 2);
        assert!(!dir.join("sentinel").exists());
        assert_eq!(original, fs::read(dir.join("flow.json")).unwrap());
        assert_eq!(report(dir, &["runs"], 0), json!([]));
    }
    // A valid destination can become an alias after a run. The old snapshot
    // must still be viewable and retry must leave its revision unchanged.
    flow(
        dir,
        json!({"version":1,"nodes":[
        {"id":"first","task":{"kind":"shell","command":"echo x >> sentinel"}},
        {"id":"dest","task":{"kind":"text_output","path":"alias/flow.json","overwrite":true}}
    ],"edges":[{"from":"first.out","to":"dest.in"}]}),
    );
    let run = report(dir, &["run", "flow.json"], 0);
    let id = run["run_id"].as_str().unwrap();
    fs::remove_file(dir.join("alias")).unwrap();
    symlink(dir, dir.join("alias")).unwrap();
    report(dir, &["retry", id, "--from", "first"], 2);
    report(dir, &["retry", id, "--all"], 2);
    let after = report(dir, &["show", id], 0);
    assert_eq!(run["revision"], after["revision"]);
    assert_eq!(fs::read(dir.join("sentinel")).unwrap(), b"x\n");
}

#[test]
fn workflow_moved_after_preflight_is_protected_at_publication() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let other = br#"{"version":1,"nodes":[],"edges":[]}"#;
    fs::write(dir.join("other"), other).unwrap();
    fs::write(dir.join("result"), b"old data").unwrap();
    flow(
        dir,
        json!({"version":1,"nodes":[
        {"id":"move","task":{"kind":"shell","command":"mv other result && printf data"}},
        {"id":"write","task":{"kind":"text_output","path":"result","overwrite":true}}
    ],"edges":[{"from":"move.out","to":"write.in"}]}),
    );
    let run = report(dir, &["run", "flow.json"], 1);
    assert_eq!(run["nodes"]["move"]["status"], "succeeded");
    assert!(
        run["nodes"]["write"]["error"]
            .as_str()
            .unwrap()
            .contains("overwrite the workflow")
    );
    assert_eq!(fs::read(dir.join("result")).unwrap(), other);
    // No access to the browser index is needed to recognise a document.
    cli(dir, &["validate", "flow.json"], 2);
}

#[test]
fn piped_results_without_a_final_newline_report_write_failure() {
    use std::io;
    use std::process::Stdio;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    flow(
        dir,
        json!({"version":1,"nodes":[
        {"id":"data","task":{"kind":"json_input","value":{"ok":true}}},
        {"id":"out","task":{"kind":"json_output"}}
    ],"edges":[{"from":"data.out","to":"out.in"}]}),
    );
    let (reader, writer) = io::pipe().unwrap();
    drop(reader);
    let result = Command::new(env!("CARGO_BIN_EXE_weave"))
        .current_dir(dir)
        .env("WEAVE_STATE_DIR", dir.join("state"))
        .args(["run", "flow.json", "--ephemeral"])
        .stdout(Stdio::from(writer))
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(2), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stderr).contains("stdout"));
}
