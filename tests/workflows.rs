use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

use serde_json::{Value, json};
use weave::{
    document::parse,
    engine::{State, Update},
    plan::Plan,
};

fn shell(id: &str, command: &str, inputs: Value) -> Value {
    json!({"id":id, "task":{"kind":"shell", "command":command, "inputs":inputs, "timeout_ms":5000}})
}

fn plan(graph: Value) -> Plan {
    parse(&serde_json::to_vec(&graph).unwrap())
        .unwrap()
        .validate()
        .unwrap()
}

fn cli(dir: &Path, graph: &Value, code: i32) -> Value {
    fs::write(dir.join("flow.json"), graph.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_weave"))
        .current_dir(dir)
        .env("WEAVE_STATE_DIR", dir.join("state"))
        .args(["run", "flow.json", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["success"], code == 0, "{report}");
    report
}

fn nested() -> Value {
    json!({
        "version":1,
        "definitions":{
            "init":{
                "inputs":{}, "edges":[], "output":"probe.out",
                "nodes":[shell("probe", "touch started && printf ready", json!({}))]
            },
            "pack":{
                "inputs":{"note":"text","count":"json"}, "output":"join.out",
                "nodes":[
                    {"id":"setup","task":{"use":"init"}},
                    shell("join","cat",json!({"message":"text","n":"json","status":"text"}))
                ],
                "edges":[
                    {"from":"input.count","to":"join.n"},
                    {"from":"setup.out","to":"join.status"},
                    {"from":"input.note","to":"join.message"}
                ]
            }
        },
        "nodes":[
            shell("text","cat payload",json!({})),
            shell("copy","cat",json!({"in":"text"})),
            {"id":"number","task":{"kind":"shell","command":"cat number","output":"json"}},
            {"id":"box","task":{"use":"pack"}},
            shell("result","cat",json!({"in":"text"}))
        ],
        "edges":[
            {"from":"text.out","to":"copy.in"},
            {"from":"copy.out","to":"box.note"},
            {"from":"number.out","to":"box.count"},
            {"from":"box.out","to":"result.in"}
        ]
    })
}

#[test]
fn invalid_graph_never_launches_an_independent_root() {
    let dir = tempfile::tempdir().unwrap();
    for (path, value, cause) in [
        ("/edges/1/to", "box.typo", "unknown input"),
        ("/edges/0/from", "result.out", "cycle"),
        ("/definitions/init/output", "missing.out", "package output"),
    ] {
        let mut graph = nested();
        graph["nodes"]
            .as_array_mut()
            .unwrap()
            .push(shell("alarm", "touch alarm", json!({})));
        *graph.pointer_mut(path).unwrap() = json!(value);
        let report = cli(dir.path(), &graph, 2);
        assert!(
            report["error"].as_str().unwrap().contains(cause),
            "{report}"
        );
        assert_eq!(report["nodes"], json!({}));
        assert!(!dir.path().join("alarm").exists());
    }
}

#[test]
fn nested_join_preserves_typed_data_and_requires_every_external_input() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let payload = "-n '雪' \"$(touch injected)\" `touch injected`\n\0\x1b[31m";
    let number = "18446744073709551617001";
    fs::write(path.join("payload"), payload).unwrap();
    fs::write(path.join("number"), number).unwrap();
    let graph = nested();
    let nodes = &cli(path, &graph, 0)["nodes"];
    assert_eq!(nodes["copy"]["output"], payload);
    let expected = format!(
        r#"{{"message":{},"n":{number},"status":"ready"}}"#,
        json!(payload)
    );
    assert_eq!(nodes["result"]["output"], expected);
    assert!(!path.join("injected").exists());

    fs::remove_file(path.join("started")).unwrap();
    fs::write(path.join("number"), "1 2").unwrap();
    let nodes = &cli(path, &graph, 1)["nodes"];
    assert_eq!(nodes["number"]["status"], "failed");
    assert!(nodes["number"]["error"].as_str().unwrap().contains("JSON"));
    for id in ["box/setup/probe", "box/join", "result"] {
        assert_eq!(nodes[id]["status"], "blocked", "{nodes}");
    }
    assert!(!path.join("started").exists());
}

#[test]
fn rerun_blocks_the_whole_chain_before_slow_sibling_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let cwd = path.to_str().unwrap().replace('\'', "'\\''");
    let local =
        |id, script: &str, ports| shell(id, &format!("cd '{cwd}' || exit 1; {script}"), ports);
    let graph = plan(json!({
        "version":1,
        "nodes":[
            local("a","while test ! -e ready; do sleep 0.01; done; printf plausible; test ! -e fail",json!({})),
            local("b","touch ready; while test -e fail && test ! -e release; do sleep 0.01; done; printf slow",json!({})),
            local("c","printf independent",json!({})),
            local("join","touch ran; cat",json!({"left":"text","right":"text"})),
            local("tail","touch ran; cat",json!({"in":"text"}))
        ],
        "edges":[
            {"from":"a.out","to":"join.left"},
            {"from":"b.out","to":"join.right"},
            {"from":"join.out","to":"tail.in"}
        ]
    }));
    let cancel = AtomicBool::new(false);
    assert!(graph.run(2, &cancel, |_| {}).unwrap().success);
    fs::remove_file(path.join("ran")).unwrap();
    fs::remove_file(path.join("ready")).unwrap();
    fs::write(path.join("fail"), []).unwrap();

    let active = AtomicUsize::new(0);
    let report = graph
        .run(2, &cancel, |event| {
            if let Update::Status(id, record) = event {
                match record.state {
                    State::Running => assert!(active.fetch_add(1, Relaxed) < 2),
                    State::Failed { .. } | State::Succeeded { .. } => {
                        active.fetch_sub(1, Relaxed);
                    }
                    State::Blocked { .. } if id == "tail" => {
                        fs::write(path.join("release"), []).unwrap()
                    }
                    _ => {}
                }
            }
        })
        .unwrap();
    assert!(!report.success);
    assert_eq!(report.nodes["a"].state.label(), "failed");
    assert_eq!(report.nodes["b"].state.output(), Some("slow"));
    assert_eq!(report.nodes["c"].state.output(), Some("independent"));
    assert_eq!(report.nodes["join"].state.error(), Some("a failed"));
    assert_eq!(report.nodes["tail"].state.error(), Some("join blocked"));
    assert!(!path.join("ran").exists());
}

#[test]
fn cancellation_blocks_descendants_of_both_in_flight_workers() {
    let wait = "printf x; exec sleep 10";
    let graph = plan(json!({
        "version":1,
        "nodes":[
            shell("a",wait,json!({})), shell("b",wait,json!({})), shell("c","exit 1",json!({})),
            shell("left","cat",json!({"x":"text"})), shell("right","cat",json!({"y":"text"}))
        ],
        "edges":[{"from":"a.out","to":"left.x"},{"from":"b.out","to":"right.y"}]
    }));
    let ready = AtomicUsize::new(0);
    let cancel = AtomicBool::new(false);
    let report = graph
        .run(2, &cancel, |event| {
            if let Update::Chunk("a" | "b", _, b"x") = event
                && ready.fetch_add(1, Relaxed) == 1
            {
                cancel.store(true, Relaxed);
            }
        })
        .unwrap();
    assert!(!report.success);
    assert_eq!(ready.load(Relaxed), 2);
    for id in ["a", "b", "c"] {
        assert_eq!(report.nodes[id].state.label(), "cancelled", "{report:?}");
    }
    assert_eq!(report.nodes["left"].state.error(), Some("a cancelled"));
    assert_eq!(report.nodes["right"].state.error(), Some("b cancelled"));

    let skipped = graph.run(2, &cancel, |event| {
        assert!(
            matches!(event, Update::Status(_, record) if !matches!(record.state, State::Running))
        );
    }).unwrap();
    assert_eq!(skipped.nodes["left"].state.error(), Some("a cancelled"));
    assert_eq!(skipped.nodes["right"].state.error(), Some("b cancelled"));
}

#[test]
fn malformed_enum_representations_never_execute() {
    let dir = tempfile::tempdir().unwrap();
    for task in [
        json!({"kind": 0, "command": "touch alarm"}),
        json!({"kind": "shell", "command": "touch alarm", "output": {"text":{}}}),
        json!({"kind": "shell", "command": "touch alarm", "output": {"json":null}}),
        json!({"kind": "shell", "command": "touch alarm", "inputs":{"p":{"text":{}}}}),
    ] {
        let graph = json!({"version":1,"nodes":[
            shell("independent","touch alarm",json!({})), {"id":"bad","task":task}
        ],"edges":[]});
        let report = cli(dir.path(), &graph, 2);
        assert!(!dir.path().join("alarm").exists());
        assert_eq!(report["nodes"], json!({}));
        // Libraries are checked even before the first reference.
        let graph = json!({"version":1,"nodes":[
            shell("independent","touch alarm",json!({}))
        ],"edges":[],"definitions":{"bad":task}});
        assert_eq!(cli(dir.path(), &graph, 2)["nodes"], json!({}));
        assert!(!dir.path().join("alarm").exists());
    }
}

// Darwin can briefly expose a new pipe between pipe(2) and fcntl(2).
// An inherited writer has previously left a concurrent reviewer waiting on EOF.
#[cfg(target_os = "macos")]
#[test]
fn sibling_pipes_do_not_survive_exec() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"
        for fd in /dev/fd/*; do
            case "$fd" in /dev/fd/[012]) continue ;; esac
            if test -p "$fd"; then echo "inherited $fd" >&2; exit 17; fi
        done
    "#;
    let nodes: Vec<_> = (0..128)
        .map(|i| shell(&format!("job_{i}"), script, json!({})))
        .collect();
    let graph = json!({"version":1,"nodes":nodes,"edges":[]});
    fs::write(dir.path().join("many.json"), graph.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_weave"))
        .current_dir(dir.path())
        .env("WEAVE_STATE_DIR", dir.path().join("state"))
        .args(["run", "many.json", "-j", "32"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn ephemeral_api_never_silently_ignores_automatic_rollback() {
    let graph = plan(json!({"version":1,"on_failure":"rollback","nodes":[
        shell("start", "exit 42", json!({}))
    ],"edges":[]}));
    let error = graph
        .run(1, &AtomicBool::new(false), |_| panic!("dispatched a task"))
        .unwrap_err();
    assert!(error.to_string().contains("automatic rollback"));
}
