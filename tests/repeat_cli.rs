// Exercise saved counted loops across independent CLI processes.
use serde_json::{Value, json};
use std::{fs, process::Command, thread, time::Duration};
use tempfile::TempDir;

struct Project(TempDir);

impl Project {
    fn new(flow: Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("flow.json"), flow.to_string()).unwrap();
        Self(dir)
    }

    fn stdout(&self, args: &[&str], code: i32) -> Vec<u8> {
        let out = Command::new(env!("CARGO_BIN_EXE_weave"))
            .current_dir(self.0.path())
            .env("WEAVE_STATE_DIR", self.0.path().join("state"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?}: {out:?}");
        out.stdout
    }

    fn cli(&self, args: &[&str], code: i32) -> Value {
        serde_json::from_slice(&self.stdout(&[args, &["--json"]].concat(), code)).unwrap()
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.0.path().join(file)).unwrap()
    }
}

#[test]
fn join_can_finish_but_end_waits_for_an_active_producer_of_a_skipped_consumer() {
    let start = r#"pass=${WEAVE_STEP_ID##*@}
        cat > "input.$pass"
        printf '{"pass":%s,"ok":true}' "$pass""#;
    // The false arm excludes unused, so join can finish with w still in flight.
    let delayed = r#"cat >/dev/null
        if test "$WEAVE_STEP_ID" = w/@2 && test "$WEAVE_ATTEMPT" = 1; then
            echo "$WEAVE_RUN_ID" > tmp && mv tmp ready
            until test -f release; do sleep 0.01; done
            exit 7
        fi"#;
    // The whole End package must wait, including work before its output step.
    let p = Project::new(json!({"version":1,"definitions":{
        "publish":{"inputs":{"in":"json"},"nodes":[
            {"id":"setup","task":{"kind":"shell","command":"cat","inputs":{"in":"json"},"output":"json"}},
            {"id":"finish","task":{"kind":"json_output"}}
        ],"edges":[{"from":"input.in","to":"setup.in"},{"from":"setup.out","to":"finish.in"}],
        "output":"finish.out"}
    },"nodes":[
        {"id":"start","task":{"kind":"shell","command":start,"inputs":{"prev":"json"},"output":"json"}},
        {"id":"w","max_steps":4,"task":{"kind":"shell","command":delayed,"inputs":{"in":"json"},"timeout_ms":5000}},
        {"id":"pick","task":{"kind":"decision","mode":"if","pointer":"/ok"}},
        {"id":"unused","task":{"kind":"shell","command":"exit 8","inputs":{"arm":"json","w":"text"}}},
        {"id":"join","task":{"kind":"join","inputs":{"active":"json","unused":"text"}}},
        {"id":"end","task":{"use":"publish"}},
        {"id":"exit","task":{"kind":"shell","command":"tee published","inputs":{"in":"json"}}}
    ],"edges":[
        {"from":"start.out","to":"w.in"},{"from":"start.out","to":"pick.in"},
        {"from":"pick.false","to":"unused.arm"},{"from":"w.out","to":"unused.w"},
        {"from":"pick.true","to":"join.active"},{"from":"unused.out","to":"join.unused"},
        {"from":"join.out","to":"end.in"},{"from":"end.out","to":"exit.in"}
    ],"loops":[{"start":"start","end":"end","repeats":2,"feedback":"start.prev"}]}));
    let root = p.0.path();
    let failed = thread::scope(|scope| {
        let run = scope.spawn(|| p.cli(&["run", "flow.json", "-j4"], 1));
        while !run.is_finished() {
            if root.join("ready").exists() {
                let live = p.cli(&["show", p.read("ready").trim()], 0);
                let nodes = &live["nodes"];
                if nodes["join/@2"]["status"] == "succeeded" {
                    fs::write(root.join("release"), "").unwrap();
                    assert_eq!(nodes["w/@2"]["status"], "running");
                    assert_eq!(nodes["unused/@2"]["status"], "skipped");
                    assert_eq!(nodes["end/@2/setup"]["status"], "pending");
                    assert_eq!(nodes["end/@2/finish"]["status"], "pending");
                    break;
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        run.join().unwrap()
    });
    assert!(
        root.join("release").exists(),
        "Join never completed while w was running"
    );
    let id = failed["run_id"].as_str().unwrap();
    assert_eq!(failed["nodes"]["w/@2"]["status"], "failed");
    assert_eq!(failed["outputs"]["end"], "end/@3/finish");
    for step in [
        "end/@2/setup",
        "end/@2/finish",
        "start/@3",
        "end/@3/finish",
        "exit",
    ] {
        assert_eq!(failed["nodes"][step]["status"], "blocked", "{step}");
        assert_eq!(failed["nodes"][step]["attempt"], 0);
    }
    assert!(!root.join("published").exists());
    assert_eq!(p.read("input.1"), "{}");
    assert_eq!(
        p.read("input.2"),
        failed["nodes"]["end/@1/finish"]["output"]
    );

    fs::remove_file(root.join("flow.json")).unwrap();
    let preview = p.cli(&["retry", id, "--from", "w/@2", "--dry-run"], 0);
    assert_eq!(preview["execute"][0], "w/@2");
    assert_eq!(p.cli(&["show", id], 0), failed);
    let done = p.cli(&["retry", id, "--from", "w/@2"], 0);
    for step in ["w/@1", "end/@1/finish", "start/@2", "pick/@2", "join/@2"] {
        assert_eq!(done["nodes"][step], failed["nodes"][step], "{step}");
    }
    assert_eq!(done["nodes"]["w/@2"]["attempt"], 2);
    assert_eq!(p.read("input.3"), done["nodes"]["end/@2/finish"]["output"]);
    assert_eq!(
        p.read("published"),
        done["nodes"]["end/@3/finish"]["output"]
    );
    assert_eq!(
        serde_json::from_str::<Value>(&p.read("published")).unwrap(),
        json!({"active":{"ok":true,"pass":3}})
    );
}

#[test]
fn skipped_end_cannot_publish_an_earlier_success_or_start_another_pass() {
    let p = Project::new(json!({"version":1,"nodes":[
        {"id":"start","task":{"kind":"shell","command":r#"test "$WEAVE_STEP_ID" = start/@1 && printf true || printf false"#,"output":"json"}},
        {"id":"pick","task":{"kind":"decision","mode":"if"}},
        {"id":"end","task":{"kind":"json_output"}},
        {"id":"exit","task":{"kind":"shell","command":"tee published","inputs":{"in":"json"}}}
    ],"edges":[
        {"from":"start.out","to":"pick.in"},{"from":"pick.true","to":"end.in"},
        {"from":"end.out","to":"exit.in"}
    ],"loops":[{"start":"start","end":"end","repeats":2}]}));
    let saved = p.cli(&["run", "flow.json"], 0);
    assert_eq!(saved["nodes"]["end/@1"]["output"], "true");
    assert_eq!(saved["outputs"]["end"], "end/@3");
    assert_eq!(saved["results"], json!(["end/@3"]));
    for step in ["end/@2", "start/@3", "end/@3", "exit"] {
        assert_eq!(saved["nodes"][step]["status"], "skipped", "{step}");
        assert_eq!(saved["nodes"][step]["attempt"], 0);
    }
    assert!(p.stdout(&["run", "flow.json", "--ephemeral"], 0).is_empty());
    assert!(!p.0.path().join("published").exists());
}

#[test]
fn retrying_a_single_card_spends_the_last_start_without_publishing() {
    let p = Project::new(json!({"version":1,"nodes":[
        {"id":"revise","max_steps":2,"task":{"kind":"shell","inputs":{"prev":"text"},
         "command":r#"cat; test "$WEAVE_ATTEMPT" = 2 && printf repaired"#}},
        {"id":"exit","task":{"kind":"shell","command":"cat","inputs":{"in":"text"}}}
    ],"edges":[{"from":"revise.out","to":"exit.in"}],
    "loops":[{"start":"revise","end":"revise","repeats":1,"feedback":"revise.prev"}]}));
    let failed = p.cli(&["run", "flow.json"], 1);
    let id = failed["run_id"].as_str().unwrap();
    assert_eq!(failed["nodes"]["revise/@1"]["status"], "failed");
    // Even with no explicit result, stdout must not show the repaired first pass.
    assert!(p.stdout(&["retry", id, "--from", "revise"], 1).is_empty());
    let retried = p.cli(&["show", id], 0);
    assert_eq!(retried["nodes"]["revise/@1"]["output"], "repaired");
    assert_eq!(retried["nodes"]["revise/@1"]["attempt"], 2);
    assert_eq!(retried["nodes"]["revise/@2"]["status"], "limited");
    assert_eq!(retried["nodes"]["revise/@2"]["attempt"], 0);
    assert_eq!(retried["nodes"]["exit"]["status"], "blocked");
}

#[test]
fn detached_passes_run_in_sequence_and_undo_each_saved_output_in_reverse() {
    let command = r#"printf '%s/' "$WEAVE_STEP_ID"; cat"#;
    let undo = r#"{ printf '%s=' "$WEAVE_STEP_ID"; cat; echo; } >> undo"#;
    let p = Project::new(json!({"version":1,"nodes":[
        {"id":"seed","task":{"kind":"text_input","value":"fixed"}},
        {"id":"start","task":{"kind":"shell","command":command,"inputs":{"seed":"text"},"compensate":undo}},
        {"id":"end","task":{"kind":"shell","command":command,"inputs":{"in":"text"},"compensate":undo}},
        {"id":"exit","task":{"kind":"text_output"}}
    ],"edges":[
        {"from":"seed.out","to":"start.seed"},{"from":"start.out","to":"end.in"},
        {"from":"end.out","to":"exit.in"}
    ],"loops":[{"start":"start","end":"end","repeats":1}]}));
    let saved = p.cli(&["run", "flow.json", "-j4"], 0);
    let id = saved["run_id"].as_str().unwrap();
    assert_eq!(saved["nodes"]["exit"]["output"], "end/@2/start/@2/fixed");
    let history = p.cli(&["show", id, "--history"], 0);
    let events = history.as_array().unwrap();
    let index = |step, status| {
        events
            .iter()
            .position(|e| e["step"] == step && e["record"]["status"] == status)
            .unwrap()
    };
    assert!(index("end/@1", "succeeded") < index("start/@2", "running"));
    assert_eq!(p.cli(&["rollback", id], 0)["status"], "rolled_back");
    assert_eq!(
        p.read("undo"),
        "end/@2=end/@2/start/@2/fixed\nstart/@2=start/@2/fixed\nend/@1=end/@1/start/@1/fixed\nstart/@1=start/@1/fixed\n"
    );
}

#[test]
fn a_package_start_cannot_release_the_body_through_a_skipped_consumer() {
    let p = Project::new(json!({"version":1,"definitions":{
        "start":{"inputs":{},"nodes":[
            {"id":"value","task":{"kind":"json_input","value":{"ok":true}}},
            {"id":"pick","task":{"kind":"decision","mode":"if","pointer":"/ok"}},
            {"id":"work","task":{"kind":"shell","command":"exit 7","inputs":{}}},
            {"id":"unused","task":{"kind":"shell","command":"exit 8","inputs":{"arm":"json","w":"text"}}},
            {"id":"join","task":{"kind":"join","inputs":{"active":"json","unused":"text"}}}
        ],"edges":[
            {"from":"value.out","to":"pick.in"},{"from":"pick.false","to":"unused.arm"},
            {"from":"work.out","to":"unused.w"},{"from":"pick.true","to":"join.active"},
            {"from":"unused.out","to":"join.unused"}
        ],"output":"join.out"}
    },"nodes":[
        {"id":"start","task":{"use":"start"}},
        {"id":"body","task":{"kind":"shell","command":"tee leaked","inputs":{"in":"json"}}},
        {"id":"end","task":{"kind":"text_output"}}
    ],"edges":[{"from":"start.out","to":"body.in"},{"from":"body.out","to":"end.in"}],
    "loops":[{"start":"start","end":"end","repeats":1}]}));
    let failed = p.cli(&["run", "flow.json", "--ephemeral"], 1);
    assert_eq!(failed["nodes"]["start/@1/work"]["status"], "failed");
    assert_eq!(failed["nodes"]["body/@1"]["status"], "blocked");
    assert!(!p.0.path().join("leaked").exists());
}

#[test]
fn an_internal_result_cannot_make_the_cli_print_unrelated_inputs() {
    for command in ["cat", "exit 1"] {
        let p = Project::new(json!({"version":1,"nodes":[
            {"id":"context","task":{"kind":"text_input","value":"private context"}},
            {"id":"result","task":{"kind":"text_output"}},
            {"id":"end","task":{"kind":"shell","command":command,"inputs":{"a":"text"}}}
        ],"edges":[{"from":"context.out","to":"result.in"},{"from":"result.out","to":"end.a"}],
        "loops":[{"start":"result","end":"end","repeats":0}]}));
        assert!(
            p.stdout(
                &["run", "flow.json", "--ephemeral"],
                i32::from(command != "cat")
            )
            .is_empty()
        );
    }
}

#[test]
fn chained_regions_consume_only_the_final_values() {
    let p = Project::new(json!({"version":1,"nodes":[
        {"id":"a","task":{"kind":"shell","command":"cat && printf a","inputs":{"prev":"text"}}},
        {"id":"b","task":{"kind":"shell","command":"cat && printf b","inputs":{"in":"text"}}},
        {"id":"c","task":{"kind":"text_output"}}
    ],"edges":[{"from":"a.out","to":"b.in"},{"from":"b.out","to":"c.in"}],
    "loops":[{"start":"b","end":"c","repeats":1},{"start":"a","end":"a","repeats":2,"feedback":"a.prev"}]}));
    let done = p.cli(&["run", "flow.json", "--ephemeral"], 0);
    assert_eq!(done["results"], json!(["c/@2"]));
    for step in ["b/@1", "b/@2", "c/@2"] {
        assert_eq!(done["nodes"][step]["output"], "aaab");
    }
    assert_eq!(p.stdout(&["run", "flow.json", "--ephemeral"], 0), b"aaab");
}
