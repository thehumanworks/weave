// Exercise each decision in a new process, including the shell's view of the run.
use std::{fs, path::PathBuf, process::Command};

use serde_json::{Value, json};
use tempfile::TempDir;

struct Project(TempDir);

impl Project {
    fn new(graph: Value) -> Self {
        let p = Self(tempfile::tempdir().unwrap());
        fs::create_dir(p.work()).unwrap();
        p.write("flow.json", &graph.to_string());
        p
    }

    fn work(&self) -> PathBuf {
        self.0.path().join("work")
    }

    fn write(&self, file: &str, contents: &str) {
        fs::write(self.work().join(file), contents).unwrap();
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.work().join(file)).unwrap()
    }

    fn command(&self, program: &str) -> Command {
        let mut cmd = Command::new(program);
        // Never inherit the caller's index (for instance inside a Git hook).
        for (key, _) in std::env::vars_os() {
            if key.as_encoded_bytes().starts_with(b"GIT_") {
                cmd.env_remove(key);
            }
        }
        cmd.current_dir(self.work())
            .env("WEAVE_STATE_DIR", self.0.path().join("state"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null");
        cmd
    }

    fn cli(&self, args: &[&str], code: i32) -> Value {
        let output = self
            .command(env!("CARGO_BIN_EXE_weave"))
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        if code == 2 {
            assert_eq!(result["success"], false);
            assert!(result["error"].is_string(), "{result}");
        }
        result
    }

    fn git(&self, args: &[&str]) -> String {
        let output = self.command("git").args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn stage(&self, text: &str) -> String {
        self.write("index.txt", text);
        self.git(&["add", "index.txt"]);
        self.git(&["diff", "--staged"])
    }
}

fn shell(id: &str, command: &str, inputs: Value) -> Value {
    json!({"id":id,"task":{"kind":"shell","command":command,"inputs":inputs}})
}

fn joined(report: &Value) -> Value {
    serde_json::from_str(report["nodes"]["join"]["output"].as_str().unwrap()).unwrap()
}

#[test]
fn scoped_retry_uses_saved_diff_and_commands_but_fresh_run_reads_new_index() {
    let review = r#"echo "$WEAVE_RUN_ID $WEAVE_STEP_ID $WEAVE_PHASE $WEAVE_ATTEMPT $WEAVE_EFFECT_ID" >> trace
        test -f ready && cat"#;
    let p = Project::new(json!({"version":1,"nodes":[
        shell("diff","echo d >> captured; git diff --staged",json!({})),
        shell("claude","echo c >> captured; cat",json!({"patch":"text"})),
        shell("codex",review,json!({"patch":"text"})),
        shell("join","cat",json!({"claude":"text","codex":"text"}))
    ],"edges":[
        {"from":"diff.out","to":"claude.patch"},{"from":"diff.out","to":"codex.patch"},
        {"from":"claude.out","to":"join.claude"},{"from":"codex.out","to":"join.codex"}
    ]}));
    p.git(&["init", "-q"]);
    let old = p.stage("first\n");
    let failed = p.cli(&["run", "flow.json"], 1);
    let id = failed["run_id"].as_str().unwrap();
    assert_eq!(failed["nodes"]["join"]["status"], "blocked");
    assert_eq!(failed["nodes"]["claude"]["output"], old);

    let new = p.stage("second\n");
    assert_ne!(old, new);
    p.write("ready", "");
    p.write("flow.json", "{}");
    let snapshot = p.cli(&["show", id, "--workflow"], 0);
    assert_eq!(snapshot["nodes"][2]["task"]["command"], review);
    let preview = p.cli(&["retry", id, "--from", "codex", "--dry-run"], 0);
    assert_eq!(preview["execute"], json!(["codex", "join"]));
    assert_eq!(preview["kept"], json!(["diff", "claude"]));
    // A node named codex can be an arbitrary shell command.
    assert_eq!(
        preview["commands"]["codex"],
        json!({"kind":"shell", "instruction": review})
    );
    assert_eq!(p.cli(&["show", id], 0), failed);
    let rev = preview["revision"].to_string();
    let repaired = p.cli(&["retry", id, "--from", "codex", "--revision", &rev], 0);
    assert_eq!(repaired["run_id"], id);
    assert_eq!(joined(&repaired), json!({"claude":old,"codex":old}));
    assert_eq!(p.read("captured"), "d\nc\n");
    assert_eq!(
        p.read("trace"),
        format!(
            "{id} codex forward 1 {id}/codex/forward\n{id} codex forward 2 {id}/codex/forward\n"
        )
    );
    let history = p.cli(&["show", id, "--history"], 0);
    let attempts: Vec<_> = history
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["step"] == "codex" && e["record"]["status"] == "running")
        .map(|e| &e["record"]["attempt"])
        .collect();
    assert_eq!(attempts, [1, 2]);

    p.cli(&["retry", id, "--all", "--revision", &rev], 2);
    assert_eq!(p.cli(&["runs"], 0).as_array().unwrap().len(), 1);
    let fresh = p.cli(&["retry", id, "--all"], 0);
    assert_ne!(fresh["run_id"], id);
    assert_eq!(fresh["nodes"]["codex"]["attempt"], 1);
    assert_eq!(joined(&fresh), json!({"claude":new,"codex":new}));
    assert_eq!(p.read("captured"), "d\nc\nd\nc\n");
    assert_eq!(p.cli(&["show", id], 0), repaired);
}

#[test]
fn repairing_one_package_leaves_the_join_and_its_inputless_setup_blocked() {
    // "build_docs" shares a prefix with the selected package, but is a sibling.
    let p = Project::new(json!({"version":1,"definitions":{
        "source":{"inputs":{},"edges":[],"output":"emit.out",
            "nodes":[shell("emit","cat left",json!({}))]},
        "merge":{"inputs":{"a":"text","b":"text"},"output":"combine.out","nodes":[
            shell("setup","echo once >> started; printf ok",json!({})),
            shell("combine","cat",json!({"a":"text","b":"text","state":"text"}))
        ],"edges":[
            {"from":"input.a","to":"combine.a"},{"from":"input.b","to":"combine.b"},
            {"from":"setup.out","to":"combine.state"}
        ]}
    },"nodes":[
        {"id":"build","task":{"use":"source"}},shell("build_docs","cat right",json!({})),
        {"id":"box","task":{"use":"merge"}},shell("join","cat",json!({"data":"text"}))
    ],"edges":[
        {"from":"build.out","to":"box.a"},{"from":"build_docs.out","to":"box.b"},
        {"from":"box.out","to":"join.data"}
    ]}));
    let failed = p.cli(&["run", "flow.json"], 1);
    let id = failed["run_id"].as_str().unwrap();
    for step in ["build/emit", "build_docs"] {
        assert_eq!(failed["nodes"][step]["status"], "failed");
    }
    p.write("left", "L");
    p.write("right", "R");
    let preview = p.cli(&["retry", id, "--from", "build", "--dry-run"], 0);
    assert_eq!(preview["execute"], json!(["build/emit"]));
    assert_eq!(
        preview["blocked"],
        json!(["box/setup", "box/combine", "join"])
    );
    let partial = p.cli(&["retry", id, "--from", "build"], 1);
    assert_eq!(partial["nodes"]["build/emit"]["output"], "L");
    assert_eq!(
        partial["nodes"]["build_docs"],
        failed["nodes"]["build_docs"]
    );
    for step in ["box/setup", "box/combine", "join"] {
        assert_eq!(partial["nodes"][step]["status"], "blocked");
    }
    assert!(!p.work().join("started").exists());
    p.write("left", "modified");
    let done = p.cli(&["retry", id], 0);
    assert_eq!(joined(&done), json!({"a":"L","b":"R","state":"ok"}));
    assert_eq!(p.read("started"), "once\n");
}

#[test]
fn automatic_rollback_stops_at_failed_hook_and_continues_in_reverse_order() {
    let hook = r#"echo "$WEAVE_STEP_ID $WEAVE_ATTEMPT $WEAVE_EFFECT_ID" >> undo
        cat >> undo
        test "$WEAVE_STEP_ID" != reserve || test -f fixed"#;
    let step = |id, command| {
        let mut node = shell(id, command, json!({"prev":"text"}));
        node["task"]["compensate"] = json!(hook);
        node
    };
    let p = Project::new(json!({"version":1,"on_failure":"rollback","nodes":[
        shell("read","touch started; printf read",json!({})),
        step("create",r"printf 'C\n'"),step("reserve",r"printf 'R\000\n'"),
        step("dispatch",r"printf 'S\n'"),step("fail","exit 7")
    ],"edges":[
        {"from":"read.out","to":"create.prev"},{"from":"create.out","to":"reserve.prev"},
        {"from":"reserve.out","to":"dispatch.prev"},{"from":"dispatch.out","to":"fail.prev"}
    ]}));
    p.cli(&["run", "flow.json", "--ephemeral"], 2);
    assert!(!p.work().join("started").exists());
    let failed = p.cli(&["run", "flow.json"], 1);
    let id = failed["run_id"].as_str().unwrap();
    assert_eq!(failed["status"], "rollback_failed");
    assert_eq!(failed["rollback"]["reserve"]["status"], "failed");
    let first =
        format!("dispatch 1 {id}/dispatch/rollback\nS\nreserve 1 {id}/reserve/rollback\nR\0\n");
    assert_eq!(p.read("undo"), first);
    p.cli(&["retry", id], 2);
    let preview = p.cli(&["rollback", id, "--dry-run"], 0);
    assert_eq!(preview["execute"], json!(["reserve", "create"]));
    assert_eq!(preview["uncompensated"], json!(["read"]));
    p.write("fixed", "");
    let done = p.cli(&["rollback", id], 0);
    assert_eq!(done["status"], "rolled_back");
    assert_eq!(done["uncompensated"], json!(["read"]));
    assert_eq!(
        p.read("undo"),
        format!("{first}reserve 2 {id}/reserve/rollback\nR\0\ncreate 1 {id}/create/rollback\nC\n")
    );
}

#[test]
fn ephemeral_skips_storage_and_manual_rollback_uses_the_saved_success() {
    let p = Project::new(json!({"version":1,"edges":[],"nodes":[
        {"id":"save","task":{"kind":"shell","command":"cat data","compensate":"cat > undo"}}
    ]}));
    p.write("data", "unsaved");
    let transient = p.cli(&["run", "flow.json", "--ephemeral"], 0);
    assert_eq!(transient["nodes"]["save"]["output"], "unsaved");
    assert!(!p.0.path().join("state").exists());
    p.write("data", "saved");
    let saved = p.cli(&["run", "flow.json"], 0);
    let id = saved["run_id"].as_str().unwrap();
    p.write("data", "modified");
    let preview = p.cli(&["rollback", id, "--dry-run"], 0);
    assert_eq!(preview["execute"], json!(["save"]));
    assert!(!p.work().join("undo").exists());
    assert_eq!(p.cli(&["show", id], 0), saved);
    let done = p.cli(&["rollback", id], 0);
    assert_eq!(p.read("undo"), "saved");
    p.cli(
        &["forget", id, "--revision", &preview["revision"].to_string()],
        2,
    );
    assert_eq!(p.cli(&["show", id], 0), done);
    p.cli(&["forget", id], 0);
    assert_eq!(p.cli(&["runs"], 0), json!([]));
    p.cli(&["show", id, "--history"], 2);
}

#[test]
fn a_replacement_directory_at_the_same_path_cannot_receive_a_retry() {
    let p = Project::new(json!({"version":1,"edges":[],"nodes":[
        shell("job","touch launched; test -f ready",json!({}))
    ]}));
    let failed = p.cli(&["run", "flow.json"], 1);
    let id = failed["run_id"].as_str().unwrap();
    fs::rename(p.work(), p.0.path().join("original")).unwrap();
    fs::create_dir(p.work()).unwrap();
    p.write("ready", "");
    p.cli(&["retry", id], 2);
    assert!(!p.work().join("launched").exists());
    assert_eq!(p.cli(&["show", id], 0), failed);
}

#[test]
fn an_old_failure_does_not_undo_a_successful_scoped_repair() {
    let p = Project::new(
        json!({"version":1,"on_failure":"rollback","edges":[],"nodes":[
            {"id":"a","task":{"kind":"shell","command":"test -f ready && echo ok",
                "compensate":"cat > unexpected"}},
            shell("b","test -f fixed",json!({}))
        ]}),
    );
    let initial = p.cli(&["run", "flow.json"], 1);
    let id = initial["run_id"].as_str().unwrap();
    p.write("ready", "");
    let preview = p.cli(&["retry", id, "--from", "a", "--dry-run"], 0);
    let repaired = p.cli(&["retry", id, "--from", "a"], 1);
    assert!(!p.work().join("unexpected").exists());
    assert_eq!(repaired["status"], "failed");
    assert_eq!(preview["retained_failures"], json!(["b"]));
    assert_eq!(preview["on_failure"], "rollback");
    let preview = p.cli(&["retry", id, "--dry-run"], 0);
    assert_eq!(preview["undo_if_failed"]["a"], "cat > unexpected");
    p.write("fixed", "");
    let done = p.cli(&["retry", id], 0);
    assert_eq!(done["nodes"]["a"], repaired["nodes"]["a"]);
}

#[test]
fn a_retained_cancellation_does_not_suppress_rollback_on_a_new_failure() {
    // With one worker, z stays unstarted. Stop the first shell until the
    // driver's interrupt handler cancels it, without racing a normal exit.
    let command = r#"if [ "$WEAVE_ATTEMPT" = 1 ]; then
        kill -INT "$PPID"
        kill -STOP "$$"
    fi
    printf receipt"#;
    let p = Project::new(json!({"version":1,"on_failure":"rollback","nodes":[
        {"id":"a","task":{"kind":"shell","command":command,
            "timeout_ms":5000,"compensate":"cat >> undo"}},
        shell("b","cat > /dev/null; exit 42",json!({"x":"text"})),
        shell("z","exit 3",json!({}))
    ],"edges":[{"from":"a.out","to":"b.x"}]}));
    let initial = p.cli(&["run", "flow.json", "-j1"], 130);
    let id = initial["run_id"].as_str().unwrap();
    assert_eq!(initial["nodes"]["a"]["status"], "cancelled");
    assert_eq!(initial["nodes"]["z"]["status"], "cancelled");
    assert_eq!(initial["nodes"]["z"]["attempt"], 0);
    let preview = p.cli(&["retry", id, "--from", "a", "--dry-run"], 0);
    assert_eq!(preview["undo_if_failed"]["a"], "cat >> undo");
    let retried = p.cli(&["retry", id, "--from", "a"], 1);
    assert_eq!(retried["nodes"]["z"], initial["nodes"]["z"]);
    assert_eq!(retried["nodes"]["b"]["status"], "failed");
    assert_eq!(retried["status"], "rolled_back");
    assert_eq!(p.read("undo"), "receipt");
}

#[test]
fn a_failed_hook_can_be_verified_after_its_effect_without_replaying_it() {
    let p = Project::new(
        json!({"version":1,"edges":[{"from":"source.out","to":"save.x"}],"nodes":[
            {"id":"source","task":{"kind":"shell","command":"echo start","compensate":"cat >> undo"}},
            {"id":"save","task":{"kind":"shell","command":"cat","inputs":{"x":"text"},
             "compensate":r"echo saved >> undo; printf '\377'"}}
        ]}),
    );
    let result = p.cli(&["run", "flow.json"], 0);
    let id = result["run_id"].as_str().unwrap();
    let failed = p.cli(&["rollback", id], 1);
    assert_eq!(failed["status"], "rollback_failed");
    assert!(
        failed["rollback"]["save"]["error"]
            .as_str()
            .unwrap()
            .contains("UTF-8")
    );
    assert_eq!(failed["rollback"]["source"]["status"], "pending");
    let revision = failed["revision"].to_string();
    p.cli(
        &["resolve", id, "source", "--revision", &revision, "--undone"],
        2,
    );
    let verified = p.cli(
        &["resolve", id, "save", "--revision", &revision, "--undone"],
        0,
    );
    assert_eq!(verified["status"], "rollback_interrupted");
    assert_eq!(p.read("undo"), "saved\n");
    p.cli(&["rollback", id], 0);
    assert_eq!(p.read("undo"), "saved\nstart\n");
}
