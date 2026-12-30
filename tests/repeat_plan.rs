use serde_json::{Value, json};
use weave::{document::parse, model::Workflow};

fn example() -> Value {
    serde_json::from_str(include_str!("../examples/repeat.json")).unwrap()
}

fn graph(value: Value) -> Workflow {
    serde_json::from_value(value).unwrap()
}

#[test]
fn invalid_repeat_declarations_fail_before_expansion() {
    for (key, value, reason) in [
        ("start", json!("missing"), "unknown loop start"),
        ("end", json!("missing"), "unknown loop end"),
        ("start", json!("publish"), "not downstream"),
        ("repeats", json!(256), "below 256"),
        ("repeats", json!(u32::MAX), "below 256"),
        ("repeats", json!(128), "cannot exceed"),
        ("feedback", json!("review.draft"), "must target"),
        ("feedback", json!("draft.missing"), "unknown feedback"),
    ] {
        let mut file = example();
        file["loops"][0][key] = value;
        if key == "start" {
            file["loops"][0].as_object_mut().unwrap().remove("feedback");
        }
        let error = graph(file).draft().unwrap_err();
        assert!(error.to_string().contains(reason), "{error:#}");
    }

    let mut file = example();
    file["loops"][0]["repeats"] = json!(0);
    file["nodes"][0]["task"]["inputs"]["loop"] = json!("json");
    assert!(
        graph(file)
            .draft()
            .unwrap_err()
            .to_string()
            .contains("incompatible feedback")
    );

    let mut file = example();
    file["loops"] = json!([file["loops"][0], {"start":"review","end":"publish","repeats":1}]);
    assert!(
        graph(file)
            .draft()
            .unwrap_err()
            .to_string()
            .contains("overlapping")
    );

    let mut file = example();
    file["loops"][0] =
        json!({"start":"review","end":"review","feedback":"review.draft","repeats":1});
    assert!(
        graph(file)
            .draft()
            .unwrap_err()
            .to_string()
            .contains("multiple sources")
    );
}

#[test]
fn strict_documents_and_existing_files_keep_their_shape() {
    let prefix = r#"{"version":1,"nodes":[],"edges":[],"loops":["#;
    for invalid in [
        r#"["a","b",1]"#,
        r#"{"start":"a","end":"b","repeats":1,"repeats":2}"#,
        r#"{"start":"a","end":"b","repeats":1,"count":2}"#,
        r#"{"start":"a","end":"b","repeats":-1}"#,
        r#"{"start":"a","end":"b"}"#,
    ] {
        assert!(parse(format!("{prefix}{invalid}]}}").as_bytes()).is_err());
    }
    let guarded = parse(include_bytes!("../examples/loop.json")).unwrap();
    assert!(guarded.loops.is_empty());
    assert!(
        serde_json::to_value(guarded)
            .unwrap()
            .get("loops")
            .is_none()
    );
}

#[test]
fn a_repeat_cannot_be_silently_lost_when_packaging() {
    let workflow = graph(example());
    assert!(workflow.package("review", &Default::default()).is_err());
    assert!(workflow.package("publish", &Default::default()).is_ok());
}

#[test]
fn a_single_card_can_use_the_entire_expansion_budget() {
    let mut file = example();
    file["nodes"].as_array_mut().unwrap().truncate(1);
    file["edges"] = json!([]);
    file["loops"][0]["end"] = json!("draft");
    file["loops"][0]["repeats"] = json!(255);
    let plan = graph(file).validate().unwrap();
    assert_eq!(plan.len(), 256);
    assert_eq!(
        plan.default_display_steps().into_iter().collect::<Vec<_>>(),
        ["draft/@256"]
    );
}
