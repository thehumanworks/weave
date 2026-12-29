use weave::{
    document::{encode, parse},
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
fn reject() {
    for v in [
        r#"{"$serde_json::private::RawValue":"{}"}"#,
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
