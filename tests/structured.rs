// Exercise real process boundaries without consulting any provider account.
use std::{env, fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

use serde_json::{Value, json};
use tempfile::TempDir;

fn fixture(provider: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let command = dir.path().join(provider);
    fs::write(
        &command,
        r#"#!/bin/sh
set -eu
test -z "${OPENAI_API_KEY+x}"
cat > input
printf '%s\n' "$@" > argv
while [ "$#" -gt 0 ]; do
    if [ "$1" = --output-schema ]; then
        printf '%s' "$2" > path
        test "$(find "$2" -perm 0600)" = "$2"
        cat "$2" > schema
    fi
    shift
done
echo private-metadata >&2
cat answer
test ! -f fail
"#,
    )
    .unwrap();
    fs::set_permissions(command, fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

fn cli(dir: &Path, args: &[&str], code: i32) -> Value {
    let mut paths = vec![dir.to_owned()];
    paths.extend(env::split_paths(&env::var_os("PATH").unwrap()));
    let result = Command::new(env!("CARGO_BIN_EXE_weave"))
        .current_dir(dir)
        .env_clear()
        .env("HOME", dir)
        .env("TMPDIR", dir)
        .env("PATH", env::join_paths(paths).unwrap())
        .env("OPENAI_API_KEY", "test-only")
        .env("WEAVE_STATE_DIR", dir.join("state"))
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(code), "{result:?}");
    let output = String::from_utf8(result.stdout).unwrap();
    assert!(!output.contains("private-metadata"), "{output}");
    serde_json::from_str(&output).unwrap()
}

fn graph(provider: &str, example: Value) -> Value {
    json!({
        "version":1,
        "nodes":[
            {"id":"review","task":{"kind":provider,"prompt":"Review.","output_example":example}},
            {"id":"next","task":{"kind":"shell","command":"cat > received && cat received","inputs":{"in":"json"}}}
        ],
        "edges":[{"from":"review.out","to":"next.in"}]
    })
}

fn answer(provider: &str, response: &str) -> String {
    if provider == "claude" {
        format!(
            r#"{{"type":"result","subtype":"success","is_error":false,"result":"private-metadata","structured_output":{response}}}"#
        )
    } else {
        response.to_owned()
    }
}

#[test]
fn codex_service_tier_is_independent_of_effort_and_omitted_by_default() {
    let folder = fixture("codex");
    let dir = folder.path();
    fs::write(dir.join("answer"), r#"{"ok":true}"#).unwrap();
    for model in ["gpt-6.2-sol", "gpt-6.3-astra"] {
        for tier in [None, Some("standard"), Some("fast")] {
            let mut flow = graph("codex", json!({"ok":true}));
            let task = &mut flow["nodes"][0]["task"];
            task["model"] = model.into();
            task["effort"] = "high".into();
            if let Some(tier) = tier {
                task["service_tier"] = tier.into();
            }
            fs::write(dir.join("flow.json"), flow.to_string()).unwrap();
            cli(dir, &["run", "flow.json", "--ephemeral"], 0);
            let argv = fs::read_to_string(dir.join("argv")).unwrap();
            assert!(argv.contains(&format!("\n--model\n{model}\n")));
            assert!(argv.contains("\n-c\nmodel_reasoning_effort=\"high\"\n"));
            assert!(argv.ends_with("\n-\n"));
            assert_eq!(
                argv.matches("--service-tier").count(),
                usize::from(tier.is_some())
            );
            if let Some(tier) = tier {
                assert!(argv.contains(&format!("\n--service-tier\n{tier}\n")));
            }
        }
    }
}

#[test]
fn providers_share_one_schema_and_publish_only_the_exact_value() {
    let example = json!({"approved":true,"findings":[{"line":1,"why":"sample"},{"line":1.25,"why":"details"}]});
    let expected = json!({
        "type":"object","additionalProperties":false,"required":["approved","findings"],
        "properties":{
            "approved":{"type":"boolean"},
            "findings":{"type":"array","items":{
                "type":"object","additionalProperties":false,"required":["line","why"],
                "properties":{"line":{"type":"number"},"why":{"type":"string"}}
            }}
        }
    });
    let response = r#"{"approved":false,"findings":[{"why":"雪","line":18446744073709551617123},{"line":1E400,"why":"x"}]}"#;
    for provider in ["claude", "codex", "pi"] {
        let folder = fixture(provider);
        let dir = folder.path();
        let read = |name| fs::read_to_string(dir.join(name)).unwrap();
        fs::write(
            dir.join("flow.json"),
            graph(provider, example.clone()).to_string(),
        )
        .unwrap();
        fs::write(dir.join("answer"), answer(provider, response)).unwrap();
        let report = cli(dir, &["run", "flow.json"], 0);
        assert_eq!(report["nodes"]["review"]["output"], response);
        assert_eq!(read("received"), response);
        assert_eq!(
            cli(dir, &["show", report["run_id"].as_str().unwrap()], 0),
            report
        );

        let argv = read("argv");
        let input = read("input");
        let schema = match provider {
            "claude" => {
                assert!(argv.contains("--output-format\njson\n--json-schema\n"));
                assert_eq!(input, "Review.");
                argv.lines().last().unwrap().to_owned()
            }
            "codex" => {
                assert!(argv.ends_with("\n-\n"));
                assert_eq!(input, "Review.");
                assert!(!Path::new(&read("path")).exists());
                read("schema")
            }
            _ => {
                assert!(input.starts_with("Review.\n\nReturn only one JSON object"));
                input.lines().last().unwrap().to_owned()
            }
        };
        assert_eq!(serde_json::from_str::<Value>(&schema).unwrap(), expected);
    }
}

#[test]
fn malformed_or_untrusted_answers_never_launch_consumers() {
    for provider in ["claude", "codex", "pi"] {
        let folder = fixture(provider);
        let dir = folder.path();
        fs::write(
            dir.join("flow.json"),
            graph(provider, json!({"ok":true})).to_string(),
        )
        .unwrap();
        let mut invalid = [
            "",
            "not json",
            "{}",
            "null",
            "[]",
            r#"{"ok":1}"#,
            r#"{"ok":"true"}"#,
            r#"{"ok":true,"extra":1}"#,
            r#"{"ok":true,"\u006fk":false}"#,
            r#"{"ok":true}{}"#,
            "```json\n{\"ok\":true}\n```",
        ]
        .map(|body| answer(provider, body))
        .to_vec();
        let valid = answer(provider, r#"{"ok":true}"#);
        if provider == "claude" {
            invalid.extend([
                valid.replace("success", "error"),
                valid.replace("false", "true"),
                valid.replace("structured_output", "json"),
                valid.replace("result\",", "message\","),
                valid.replace("\"is_error\":false", "\"is_error\":true,\"is_error\":false"),
            ]);
        }
        for body in invalid.into_iter().chain([valid.clone()]) {
            if body == valid {
                fs::write(dir.join("fail"), "").unwrap();
            }
            fs::write(dir.join("answer"), body).unwrap();
            let result = cli(dir, &["run", "flow.json", "--ephemeral"], 1);
            assert_eq!(result["nodes"]["review"]["status"], "failed");
            assert_eq!(result["nodes"]["next"]["status"], "blocked");
            assert!(!dir.join("received").exists());
        }
    }
}

#[test]
fn rejected_provider_data_stays_out_of_reports_and_history() {
    for (provider, response, reason) in [
        (
            "pi",
            r#"{"ok":false,"synthetic-private-diagnostic":true}"#,
            "unexpected field",
        ),
        (
            "codex",
            r#"{"ok":true,"synthetic-private":1,"\u0073ynthetic-private":2}"#,
            "unique keys",
        ),
        (
            "pi",
            r#"{"ok":"synthetic-private"}"#,
            r#"field "ok": expected boolean"#,
        ),
        (
            "claude",
            r#"{"type":"result","subtype":"success","is_error":"synthetic-private","structured_output":{"ok":true}}"#,
            "expected a successful Claude result",
        ),
    ] {
        let folder = fixture(provider);
        let dir = folder.path();
        fs::write(
            dir.join("flow.json"),
            graph(provider, json!({"ok":true})).to_string(),
        )
        .unwrap();
        fs::write(dir.join("answer"), response).unwrap();
        let report = cli(dir, &["run", "flow.json"], 1);
        let id = report["run_id"].as_str().unwrap();
        let history = cli(dir, &["show", id, "--history"], 0);
        let review = &report["nodes"]["review"];
        let error = review["error"].as_str().unwrap();
        assert!(error.contains(reason), "{error}");
        let events = history.as_array().unwrap();
        assert!(events.iter().any(|event| &event["record"] == review));
        for value in [report, history] {
            assert!(!value.to_string().contains("synthetic-private"), "{value}");
        }
    }
}

#[test]
fn ambiguous_examples_and_known_non_boolean_paths_fail_before_dispatch() {
    let folder = fixture("pi");
    let dir = folder.path();
    for (example, reason) in [
        (json!({"flag":null}), "null"),
        (json!({"flag":[]}), "item"),
        (json!({"flag":[[1],[]]}), "item"),
        (json!({"flag":[{"a":true},{"b":true}]}), "same shape"),
        (json!({"flag":"true"}), "boolean"),
        (json!({"typo":false}), "flag"),
    ] {
        let mut workflow = graph("pi", example);
        workflow["nodes"][1]["task"] = json!({"kind":"decision","mode":"if","pointer":"/flag"});
        fs::write(dir.join("flow.json"), workflow.to_string()).unwrap();
        let result = cli(dir, &["run", "flow.json"], 2);
        assert!(
            result["error"].as_str().unwrap().contains(reason),
            "{result}"
        );
        assert!(!dir.join("argv").exists());
    }
}

#[test]
fn recovery_validates_operator_evidence_and_rechecks_saved_results() {
    let folder = fixture("pi");
    let dir = folder.path();
    let flow = json!({"version":1,"nodes":[
        {"id":"review","task":{"kind":"pi","prompt":"Review.","output_example":{"ok":true}}}
    ],"edges":[]});
    fs::write(dir.join("flow.json"), flow.to_string()).unwrap();
    fs::write(dir.join("answer"), r#"{"ok":true}"#).unwrap();
    let done = cli(dir, &["run", "flow.json"], 0);
    let id = done["run_id"].as_str().unwrap();
    let db = || rusqlite::Connection::open(dir.join("state/weave.sqlite3")).unwrap();
    // Restore the exact committed intent before the owner recorded completion.
    db().execute_batch(
        "DELETE FROM events WHERE action='finish';
         UPDATE runs SET status='running',revision=(SELECT max(revision) FROM events);",
    )
    .unwrap();
    let pending = cli(dir, &["show", id], 0);
    assert_eq!(pending["nodes"]["review"]["status"], "unknown");
    let revision = pending["revision"].to_string();
    let resolve = [
        "resolve",
        id,
        "review",
        "--revision",
        &revision,
        "--output",
        "answer",
    ];
    fs::write(dir.join("answer"), r#"{"ok":"yes"}"#).unwrap();
    let invalid = cli(dir, &resolve, 2);
    assert!(
        invalid["error"].as_str().unwrap().contains("boolean"),
        "{invalid}"
    );
    fs::write(dir.join("answer"), r#"{"ok":false}"#).unwrap();
    let resolved = cli(dir, &resolve, 0);
    assert_eq!(resolved["nodes"]["review"]["output"], r#"{"ok":false}"#);
    assert_eq!(cli(dir, &["show", id], 0), resolved);
    db().execute(
        "UPDATE events SET record=json_set(record, '$.output', '{}') WHERE action='resolve'",
        [],
    )
    .unwrap();
    let corrupted = cli(dir, &["show", id], 2);
    assert!(
        corrupted["error"]
            .as_str()
            .unwrap()
            .contains("missing field"),
        "{corrupted}"
    );
}
