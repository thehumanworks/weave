//! A small, closed JSON Schema subset inferred from an agent's example.
//! Walk RawValue children only after checking unique keys. Going through
//! serde_json::Value could mistake a user object for a private number token.
use std::collections::BTreeMap;

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::value::RawValue;

use crate::{document, literal::JsonObject, model::MAX_COMMAND_BYTES};

#[derive(Serialize, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Shape {
    Boolean,
    String,
    Number,
    Object {
        properties: BTreeMap<String, Shape>,
        required: Vec<String>,
        #[serde(rename = "additionalProperties")]
        additional_properties: bool,
    },
    Array {
        items: Box<Shape>,
    },
}

type Object<'a> = BTreeMap<String, &'a RawValue>;

impl Shape {
    fn example(example: &JsonObject) -> Result<Self> {
        ensure!(
            example.as_str().len() <= MAX_COMMAND_BYTES,
            "output_example exceeds 96 KiB"
        );
        Self::infer(example.as_str(), 0).context("invalid output_example")
    }

    fn infer(raw: &str, depth: usize) -> Result<Self> {
        let kind = raw.as_bytes()[0];
        ensure!(
            depth < 10 || !matches!(kind, b'{' | b'['),
            "use at most 10 nested objects and arrays"
        );
        Ok(match kind {
            b'{' => {
                let mut properties = BTreeMap::new();
                for (name, value) in serde_json::from_str::<Object>(raw)? {
                    let field = Self::infer(value.get(), depth + 1)
                        .with_context(|| format!("field {name:?}"))?;
                    properties.insert(name, field);
                }
                Self::Object {
                    required: properties.keys().cloned().collect(),
                    properties,
                    additional_properties: false,
                }
            }
            b'[' => {
                let values = serde_json::from_str::<Vec<&RawValue>>(raw)?;
                let (first, rest) = values
                    .split_first()
                    .context("include an example array item")?;
                let item = Self::infer(first.get(), depth + 1).context("item 0")?;
                for (index, value) in rest.iter().enumerate() {
                    let index = index + 1;
                    let other = Self::infer(value.get(), depth + 1)
                        .with_context(|| format!("item {index}"))?;
                    ensure!(
                        item == other,
                        "item {index} must have the same shape as item 0"
                    );
                }
                Self::Array {
                    items: Box::new(item),
                }
            }
            b'n' => bail!("replace null with an example of the expected type"),
            b't' | b'f' => Self::Boolean,
            b'"' => Self::String,
            _ => Self::Number,
        })
    }

    fn check(&self, raw: &str) -> Result<()> {
        let kind = raw.as_bytes()[0];
        match self {
            Self::Boolean => ensure!(matches!(kind, b't' | b'f'), "expected boolean"),
            Self::String => ensure!(kind == b'"', "expected string"),
            Self::Number => ensure!(matches!(kind, b'-' | b'0'..=b'9'), "expected number"),
            Self::Array { items } => {
                ensure!(kind == b'[', "expected array");
                for (i, value) in serde_json::from_str::<Vec<&RawValue>>(raw)?
                    .iter()
                    .enumerate()
                {
                    items
                        .check(value.get())
                        .with_context(|| format!("item {i}"))?;
                }
            }
            Self::Object { properties, .. } => {
                ensure!(kind == b'{', "expected object");
                let mut fields = serde_json::from_str::<Object>(raw)?;
                for (key, shape) in properties {
                    let field = fields
                        .remove(key)
                        .with_context(|| format!("missing field {key:?}"))?;
                    shape
                        .check(field.get())
                        .with_context(|| format!("field {key:?}"))?;
                }
                if let Some(key) = fields.keys().next() {
                    bail!("unexpected field {key:?}");
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn schema(example: &JsonObject) -> Result<String> {
    let schema = serde_json::to_string(&Shape::example(example)?)?;
    ensure!(
        schema.len() <= MAX_COMMAND_BYTES,
        "inferred output schema exceeds 96 KiB"
    );
    Ok(schema)
}

pub fn validate(example: &JsonObject) -> Result<()> {
    schema(example).map(drop)
}

pub(crate) fn check_output(example: &JsonObject, text: &str) -> Result<()> {
    document::check_json(text).context("expected a single JSON response with unique keys")?;
    Shape::example(example)?
        .check(text.trim())
        .context("response does not match output_example")
}

/// An array example specifies the item type, never the number of results.
/// Whether the requested index exists must still be checked at runtime.
pub fn check_pointer(example: &JsonObject, pointer: &str) -> Result<()> {
    let root = Shape::example(example)?;
    let mut shape = &root;
    ensure!(
        pointer.is_empty() || pointer.starts_with('/'),
        "expected a JSON Pointer"
    );
    for token in pointer.split('/').skip(1) {
        shape = match shape {
            Shape::Object { properties, .. } => {
                let key = token.replace("~1", "/").replace("~0", "~");
                properties.get(&key).with_context(|| {
                    format!("output_example has no field {key:?} for {pointer:?}")
                })?
            }
            Shape::Array { items } => {
                ensure!(
                    token
                        .parse::<usize>()
                        .is_ok_and(|index| index.to_string() == token),
                    "invalid array index in {pointer:?}"
                );
                items
            }
            _ => bail!("cannot follow {pointer:?} through a scalar in output_example"),
        }
    }
    ensure!(
        matches!(shape, Shape::Boolean),
        "If requires a boolean at {pointer:?} in output_example"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example(text: &str) -> JsonObject {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn pointers_follow_item_types_and_escaped_names() {
        let ex = example(r#"{"a/b":[{"~tag":false,"other":42}]}"#);
        check_pointer(&ex, "/a~1b/8/~0tag").unwrap();
        for invalid in [
            "",
            "/a~1b",
            "/a~1b/01/~0tag",
            "/a~1b/0/other",
            "/missing",
            "/a~1b/0/~0tag/x",
        ] {
            assert!(check_pointer(&ex, invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn json_numbers_and_objects_remain_distinct() {
        let ex = example(r#"{"n":1E400,"o":{"$serde_json::private::Number":"123"}}"#);
        check_output(
            &ex,
            r#"{"n":-1.001,"o":{"$serde_json::private::Number":"1"}}"#,
        )
        .unwrap();
        for invalid in [
            r#"{"n":{"$serde_json::private::Number":"123"},"o":{"$serde_json::private::Number":"123"}}"#,
            r#"{"n":0,"o":123}"#,
            r#"{"n":0,"o":{"$serde_json::private::Number":"1","\u0024serde_json::private::Number":"2"}}"#,
        ] {
            assert!(check_output(&ex, invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn bounds_apply_to_both_example_and_schema() {
        let nested = |n| example(&format!(r#"{{"a":{}1{}}}"#, "[".repeat(n), "]".repeat(n)));
        validate(&nested(9)).unwrap();
        assert!(validate(&nested(10)).is_err());
        let too_long = example(&format!(r#"{{"s":"{}"}}"#, "x".repeat(MAX_COMMAND_BYTES)));
        assert!(validate(&too_long).is_err());
        let too_wide = example(&format!(r#"{{"{}":0}}"#, "x".repeat(MAX_COMMAND_BYTES / 2)));
        assert!(validate(&too_wide).is_err());
    }
}
