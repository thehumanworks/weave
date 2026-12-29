use weave::{
    document::{Document, encode, parse},
    literal::JsonObject,
    model::{Primitive, Task, Workflow},
};

fn graph(v: &str) -> String {
    format!(
        r#"{{"version":1,"nodes":[{{"id":"a","task":{{"value":{v},"kind":"json_input"}}}}],"edges":[],"definitions":{{"value":{{"kind":"json_input","value":{v}}},"pkg":{{"inputs":{{}},"nodes":[{{"id":"p","task":{{"kind":"json_input","value":{v}}}}}],"edges":[],"output":"p.out"}}}}}}"#
    )
}

#[test]
fn numbers() {
    let v = r#"{"kind":42,"a":[null,{"x":18446744073709551617,"d":-0.123456789012345678901234567890,"e":1E400},false,[],[{}]],"str":" x \" y \\\\ z ","$serde_json::private::Number":"22","deep":{"$serde_json::private::Number":"22"}}"#;
    let s = graph(&v.replace("42,", "42, \n\t"));
    let g = parse(s.as_bytes()).unwrap();
    let Task::Primitive(Primitive::JsonInput { value }) = &g.nodes[0].task else {
        panic!()
    };
    assert_eq!(value.as_str(), v);
    assert_eq!(serde_json::from_str::<Workflow>(&s).unwrap(), g);
    let e = encode(&g).unwrap();
    assert_eq!(parse(&e).unwrap(), g);
    assert_eq!(String::from_utf8(e).unwrap().matches(v).count(), 3);
}

#[test]
fn packaging_a_deep_literal_keeps_the_saved_document_readable() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("flow.json");
    // The extra workflow containers in a package must not consume literal depth.
    let value = format!(r#"{{"nodes":{}1E400{}}}"#, "[".repeat(121), "]".repeat(121));
    let graph = r#"{"version":1,"nodes":[{"id":"a","task":{"kind":"json_input","value":VALUE}}],"edges":[]}"#;
    std::fs::write(&path, graph.replace("VALUE", &value))?;
    let mut doc = Document::open(&path)?;
    let package = doc.workflow.package("a", &Default::default())?;
    doc.workflow.definitions.insert("value".to_owned(), package);
    doc.workflow.validate()?;
    doc.save()?;
    let reopened = Document::open(&path)?;
    assert_eq!(reopened.workflow, doc.workflow);
    assert_eq!(std::fs::read_to_string(path)?.matches(&value).count(), 2);
    Ok(())
}

#[test]
fn reject() {
    for v in [
        r#"{"$serde_json::private::RawValue":"{}"}"#,
        r#"{"x":[{"a":0,"\u0024serde_json::private::RawValue":{}}]}"#,
        r#"{"x":[{"a":0,"\u0061":1}]}"#,
        r#"{"a":1,"a":2}"#,
        "[]",
        "null",
        "true",
        "42",
        "18446744073709551617",
        r#""x""#,
    ] {
        assert!(parse(graph(v).as_bytes()).is_err(), "{v}");
        assert!(serde_json::from_str::<JsonObject>(v).is_err(), "{v}");
    }
    for d in [
        r#"{"kind":0,"command":"true"}"#,
        r#"{"kind":"json_input","value":{},"\u0076alue":{}}"#,
        r#"{"kind":"shell","command":"cat","inputs":{"value":"text","\u0076alue":"json"}}"#,
        r#"{"kind":"shell","command":"cat","inputs":{"value":["text"]}}"#,
        r#"{"inputs":{},"nodes":[["a",{"use":"p"}]],"edges":[],"output":"a.out"}"#,
    ] {
        let g = format!(r#"{{"version":1,"nodes":[],"edges":[],"definitions":{{"value":{d}}}}}"#);
        assert!(parse(g.as_bytes()).is_err(), "{g}");
    }
}

#[test]
fn arbitrary_precision_value_collision() {
    let source = r#"{"$serde_json::private::Number":"123"}"#;
    let value: serde_json::Value = serde_json::from_str(source).unwrap();
    assert_eq!(value.to_string(), "123");
    let literal: JsonObject = serde_json::from_str(source).unwrap();
    assert_eq!(literal.as_str(), source);
    assert_eq!(serde_json::to_string(&literal).unwrap(), source);
}
