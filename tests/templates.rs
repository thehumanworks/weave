// Exercise document parsing, compilation, shell stdin and saved runs together.
use std::{fs, path::Path, process::Command};

use serde_json::{Value, json};

fn cli(dir: &Path, args: &[&str], code: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_weave"))
        .current_dir(dir)
        .env("WEAVE_STATE_DIR", dir.join("state"))
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn run(dir: &Path, graph: Value, code: i32) -> Value {
    fs::write(dir.join("flow.json"), graph.to_string()).unwrap();
    cli(dir, &["run", "flow.json"], code)
}

fn stream(command: &str, inputs: Value) -> Value {
    json!({"kind":"shell","template":true,"command":command,"inputs":inputs})
}

#[test]
fn redirects_preserve_the_exact_stream_and_never_execute_it() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let payload = "-n '雪' \"$(touch injected)\" `touch injected`\n{{shell.out}}\0\n\n";
    fs::write(dir.join("payload"), payload).unwrap();
    for file in ["overwrite", "append"] {
        fs::write(dir.join(file), "before").unwrap();
    }
    let graph = json!({"version":1,"nodes":[
        {"id":"renamed","task":{"kind":"shell","command":"cat payload"}},
        {"id":"plain","task":{"kind":"shell","inputs":{"shell":"text"},"command":"cat > plain"}},
        {"id":"save","task":stream("{{shell.out}} > overwrite", json!({"shell":"text"}))},
        {"id":"add","task":stream("{{shell.out}} >> append", json!({"shell":"text"}))}
    ],"edges":[
        {"from":"renamed.out","to":"plain.shell"},
        {"from":"renamed.out","to":"save.shell"},
        {"from":"renamed.out","to":"add.shell"}
    ]});
    run(dir, graph, 0);
    for file in ["plain", "overwrite"] {
        assert_eq!(
            fs::read(dir.join(file)).unwrap(),
            payload.as_bytes(),
            "{file}"
        );
    }
    assert_eq!(
        fs::read_to_string(dir.join("append")).unwrap(),
        format!("before{payload}")
    );
    assert!(!dir.join("injected").exists());
}

#[test]
fn package_selects_local_ports_in_reference_order_and_still_requires_omitted_inputs() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let number = " 18446744073709551617001\n";
    fs::write(dir.join("number"), number).unwrap();
    let graph = json!({"version":1,"definitions":{
        "select":stream("{{z.out}} {{a.out}} {{z.out}} | tr x X",
            json!({"a":"json","z":"text","other":"text"})),
        "package":{"inputs":{"first":"text","second":"json","gate":"text"},
            "nodes":[{"id":"join","task":{"use":"select"}}],"output":"join.out","edges":[
                {"from":"input.first","to":"join.z"},
                {"from":"input.second","to":"join.a"},
                {"from":"input.gate","to":"join.other"}
            ]}
    },"nodes":[
        {"id":"a","task":{"kind":"shell","command":"printf x"}},
        {"id":"z","task":{"kind":"shell","command":"cat number","output":"json"}},
        {"id":"gate","task":{"kind":"shell","command":"cat gate"}},
        {"id":"box","task":{"use":"package"}}
    ],"edges":[
        {"from":"a.out","to":"box.first"},
        {"from":"z.out","to":"box.second"},
        {"from":"gate.out","to":"box.gate"}
    ]});
    let failed = run(dir, graph.clone(), 1);
    assert_eq!(failed["nodes"]["box/join"]["status"], "blocked");
    fs::write(dir.join("gate"), "unselected").unwrap();
    let done = run(dir, graph, 0);
    assert_eq!(done["nodes"]["box/join"]["output"], format!("X{number}X"));
}

#[test]
fn invalid_references_in_tasks_or_unused_presets_prevent_every_launch() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let alarm = json!({"id":"alarm","task":{"kind":"shell","command":"touch alarm"}});
    for command in [
        "{{producer.out}}",
        "{{local.out}",
        "echo {{local.out}}",
        "{{local.out}} | cat {{local.out}}",
        "{{local.out}} && echo x",
    ] {
        let task = stream(command, json!({"local":"text"}));
        for graph in [
            json!({"version":1,"nodes":[alarm,
                {"id":"producer","task":{"kind":"shell","command":"printf x"}},
                {"id":"sink","task":task}
            ],"edges":[{"from":"producer.out","to":"sink.local"}]}),
            json!({"version":1,"nodes":[alarm],"edges":[],"definitions":{"unused":task}}),
        ] {
            let report = run(dir, graph, 2);
            assert_eq!(report["nodes"], json!({}), "{command}: {report}");
            assert!(!dir.join("alarm").exists(), "{command}");
        }
    }
}

#[test]
fn retry_binds_the_saved_template_to_committed_output() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("source"), "old\n").unwrap();
    let graph = json!({"version":1,"nodes":[
        {"id":"source","task":{"kind":"shell","command":"cat source"}},
        {"id":"copy","task":stream("{{src.out}}", json!({"src":"text"}))},
        {"id":"save","task":stream("{{copy.out}} > out/data", json!({"copy":"text"}))}
    ],"edges":[
        {"from":"source.out","to":"copy.src"},
        {"from":"copy.out","to":"save.copy"}
    ]});
    let failed = run(dir, graph, 1);
    assert_eq!(failed["nodes"]["copy"]["output"], "old\n");
    let id = failed["run_id"].as_str().unwrap();
    fs::write(dir.join("flow.json"), "{}").unwrap();
    fs::write(dir.join("source"), "new\n").unwrap();
    fs::create_dir(dir.join("out")).unwrap();
    cli(dir, &["retry", id], 0);
    assert_eq!(fs::read_to_string(dir.join("out/data")).unwrap(), "old\n");
    cli(dir, &["retry", id, "--all"], 0);
    assert_eq!(fs::read_to_string(dir.join("out/data")).unwrap(), "new\n");
}

#[test]
fn old_shell_commands_keep_literal_references_even_with_a_matching_port() {
    let tmp = tempfile::tempdir().unwrap();
    let graph = json!({"version":1,"nodes":[
        {"id":"shell","task":{"kind":"shell","command":"printf value"}},
        {"id":"sink","task":{"kind":"shell","inputs":{"shell":"text"},
            "command":"printf '%s' '{{shell.out}}'; cat"}}
    ],"edges":[{"from":"shell.out","to":"sink.shell"}]});
    assert_eq!(
        run(tmp.path(), graph, 0)["nodes"]["sink"]["output"],
        "{{shell.out}}value"
    );
}
