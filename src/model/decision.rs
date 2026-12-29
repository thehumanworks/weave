use std::{cmp::Ordering, collections::BTreeSet, fmt};

use anyhow::{Result, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

use super::{DataType, MAX_PORTS};

/// Closed unit interval. Reject non-finite values before ordering or replay.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(transparent)]
pub struct Probability(#[schemars(range(min = 0, max = 1))] f64);

impl Probability {
    pub fn new(value: f64) -> Result<Self> {
        ensure!(
            (0.0..=1.0).contains(&value),
            "probability must be between 0 and 1"
        );
        Ok(Self(value))
    }

    pub fn get(self) -> f64 {
        self.0
    }
}

impl<'de> Deserialize<'de> for Probability {
    fn deserialize<D: Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        let n = f64::deserialize(reader)?;
        Self::new(n).map_err(serde::de::Error::custom)
    }
}

impl Eq for Probability {}
impl Ord for Probability {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.partial_cmp(&other.0).expect("finite probability")
    }
}
impl PartialOrd for Probability {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl fmt::Display for Probability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Arm {
    /// Stable output port. Changing the label does not affect wires.
    #[schemars(regex(pattern = r"^[a-zA-Z_][a-zA-Z0-9_-]{0,63}$"))]
    pub id: String,
    #[schemars(length(min = 1, max = 256))]
    pub name: String,
    /// What must be true of this decision's input to take this action?
    #[schemars(length(min = 1, max = 4096))]
    pub description: String,
    /// The predicate probability must be at least this high.
    pub threshold: Probability,
}

// Keep one list of fields for the visible format and the raw reader.
macro_rules! decision {
    ($variants:tt) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
        #[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
        pub enum Decision $variants

        #[derive(Deserialize, JsonSchema)]
        #[serde(rename_all = "snake_case", deny_unknown_fields, remote = "Decision")]
        enum DecisionFields $variants
    }
}
decision!({
    /// Local JSON boolean test. Both outputs carry the original input.
    If {
        /// RFC 6901 JSON Pointer. An empty string tests the root.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        pointer: String,
    },
    /// Evaluate the arms together using OpenAI Decisions.
    Model {
        #[serde(default, skip_serializing_if = "DataType::is_text")]
        #[schemars(schema_with = "super::flow_format_schema")]
        format: DataType,
        #[schemars(length(min = 1, max = MAX_PORTS))]
        arms: Vec<Arm>,
        /// Maximum qualifying arms to select. Omit to select all.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(range(min = 1, max = MAX_PORTS))]
        top_k: Option<usize>,
        /// Existing arm to select when no threshold is met.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(range(min = 1, max = 86400000))]
        timeout_ms: Option<u64>,
    },
});

impl<'de> Deserialize<'de> for Decision {
    fn deserialize<D: Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let raw = Box::<serde_json::value::RawValue>::deserialize(reader)?;
        let bytes = crate::literal::tagged(&raw, "mode").map_err(D::Error::custom)?;
        DecisionFields::deserialize(&mut serde_json::Deserializer::from_slice(&bytes))
            .map_err(D::Error::custom)
    }
}

impl Default for Decision {
    fn default() -> Self {
        Self::If {
            pointer: String::new(),
        }
    }
}

impl Decision {
    pub fn output_names(&self) -> Vec<&str> {
        match self {
            Self::If { .. } => vec!["true", "false"],
            Self::Model { arms, .. } => arms.iter().map(|arm| arm.id.as_str()).collect(),
        }
    }

    pub fn format(&self) -> DataType {
        match self {
            Self::If { .. } => DataType::Json,
            Self::Model { format, .. } => *format,
        }
    }

    pub fn exclusive(&self) -> bool {
        matches!(self, Self::If { .. } | Self::Model { top_k: Some(1), .. })
    }

    pub fn validate(&self) -> Result<()> {
        match self {
            Self::If { pointer } => {
                ensure!(
                    pointer.is_empty() || pointer.starts_with('/'),
                    "expected a JSON Pointer such as /approved, or blank for a boolean"
                );
                let mut bytes = pointer.bytes();
                while let Some(b) = bytes.next() {
                    if b == b'~' {
                        ensure!(
                            matches!(bytes.next(), Some(b'0' | b'1')),
                            "invalid JSON Pointer escape. Use ~0 for ~ and ~1 for /"
                        );
                    }
                }
            }
            Self::Model {
                format,
                arms,
                top_k,
                fallback,
                timeout_ms,
            } => {
                ensure!(!format.is_media(), "a model decision accepts text or JSON");
                ensure!(
                    (1..=MAX_PORTS).contains(&arms.len()),
                    "a model decision needs 1..{MAX_PORTS} arms"
                );
                ensure!(
                    top_k.is_none_or(|k| (1..=arms.len()).contains(&k)),
                    "top_k must be between 1 and the number of arms"
                );
                ensure!(
                    timeout_ms.is_none_or(|ms| (1..=86_400_000).contains(&ms)),
                    "timeout_ms must be 1..86400000"
                );
                let mut ids = BTreeSet::new();
                for arm in arms {
                    crate::plan::identifier(&arm.id)?;
                    ensure!(
                        ids.insert(arm.id.as_str()),
                        "duplicate decision arm {}",
                        arm.id
                    );
                    for (label, text, limit) in [
                        ("name", &arm.name, 256),
                        ("description", &arm.description, 4096),
                    ] {
                        ensure!(
                            !text.trim().is_empty()
                                && !text.contains('\0')
                                && text.chars().count() <= limit,
                            "arm {} needs a non-empty {label} up to {limit} characters without NUL",
                            arm.id
                        );
                    }
                }
                if let Some(id) = fallback {
                    ensure!(ids.contains(id.as_str()), "unknown fallback arm {id}");
                }
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{document, model::Primitive};
    use proptest::prelude::*;
    use serde_json::json;

    #[test]
    fn syntax_is_checked_before_an_if_can_run() {
        for (pointer, ok) in [
            ("", true),
            ("/approved", true),
            ("/a~1b/~0", true),
            ("a", false),
            ("/~", false),
            ("/~z", false),
        ] {
            assert_eq!(
                Decision::If {
                    pointer: pointer.into()
                }
                .validate()
                .is_ok(),
                ok
            );
        }
        for raw in ["-1", "1.0001", "1e1000", "true", "null", "\"0.5\""] {
            assert!(serde_json::from_str::<Probability>(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn a_number_lookalike_is_not_a_probability() {
        let task = r#"{"kind":"decision","mode":"model","arms":[{"id":"a","name":"a","description":"a","threshold":{"$serde_json::private::Number":"0.75"}}]}"#;
        assert!(serde_json::from_str::<Primitive>(task).is_err());
    }

    #[test]
    fn round_trip_agents_preserves_examples_and_rejects_duplicate_keys() {
        let graph = r#"{"version":1,"nodes":[{"id":"gen","task":{"kind":"pi","prompt":"ok","output_example":{"approved":true,"data":[{"n":12345678901234567890123}]} } } ],"edges":[]}"#;
        let first = document::parse(graph.as_bytes()).unwrap();
        let text = document::encode(&first).unwrap();
        assert!(
            str::from_utf8(&text)
                .unwrap()
                .contains("12345678901234567890123")
        );
        assert_eq!(document::parse(&text).unwrap(), first);
        assert!(document::parse(graph.replace("\"n\":", "\"n\":1,\"n\":").as_bytes()).is_err());
    }

    proptest! {
        #[test]
        fn threshold_round_trips(p in 0.0f64..=1.0) {
            let raw = json!({"kind":"decision","mode":"model","format":"json",
                "arms":[{"id":"b","name":"Publish","description":"Can we publish?","threshold":p},
                        {"id":"a","name":"Collect","description":"Can we collect?","threshold":0.1}],
                "top_k":1,"fallback":"b"});
            let task:Primitive=serde_json::from_str(&raw.to_string()).unwrap();
            let Primitive::Decision(Decision::Model{ref arms,..})=task else {unreachable!()};
            prop_assert_eq!(arms[0].threshold.get(),p);
            prop_assert_eq!(serde_json::from_slice::<Primitive>(&serde_json::to_vec(&task).unwrap()).unwrap(),task);
        }
    }
}
