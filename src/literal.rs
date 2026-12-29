use crate::model::{
    Agent, DataType, Decision, Definition, FileInput, FileOutput, Ports, Primitive, ResultOutput,
    Shell, Task,
};
use serde::de::Error;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;

#[derive(Debug, Clone, Serialize)]
pub struct JsonObject(Box<RawValue>);

impl PartialEq for JsonObject {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}
impl Eq for JsonObject {}

impl JsonObject {
    pub fn as_str(&self) -> &str {
        self.0.get()
    }
}

impl<'de> Deserialize<'de> for JsonObject {
    fn deserialize<D: Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        let raw = Box::<RawValue>::deserialize(reader)?;
        if !raw.get().starts_with('{') {
            return Err(D::Error::custom("expected a JSON object"));
        }
        crate::document::check_literal(raw.get()).map_err(D::Error::custom)?;
        let mut text = Box::<str>::from(raw).into_string();
        let (mut quoted, mut escaped) = (false, false);
        text.retain(|ch| {
            if ch == '"' && !escaped {
                quoted = !quoted;
            }
            escaped = ch == '\\' && !escaped;
            quoted || !ch.is_ascii_whitespace()
        });
        RawValue::from_string(text)
            .map(Self)
            .map_err(D::Error::custom)
    }
}

// Serde buffers internally tagged and untagged enums. Read the original bytes
// at each dispatch boundary so JSON inputs retain their numbers and keys.
impl<'de> Deserialize<'de> for Task {
    fn deserialize<D: Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Reference {
            #[serde(rename = "use")]
            name: String,
        }
        let raw = Box::<RawValue>::deserialize(reader)?;
        if let Ok(r) = serde_json::from_str::<Reference>(raw.get()) {
            return Ok(Self::Use { name: r.name });
        }
        primitive(&raw)
            .map(Self::Primitive)
            .map_err(D::Error::custom)
    }
}

impl<'de> Deserialize<'de> for Definition {
    fn deserialize<D: Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        let raw = Box::<RawValue>::deserialize(reader)?;
        serde_json::from_str(raw.get())
            .map(Self::Graph)
            .or_else(|_| primitive(&raw).map(Self::Preset))
            .map_err(D::Error::custom)
    }
}

impl<'de> Deserialize<'de> for Primitive {
    fn deserialize<D: Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        let raw = Box::<RawValue>::deserialize(reader)?;
        primitive(&raw).map_err(D::Error::custom)
    }
}

// Convert a visible discriminator to Serde's externally tagged form. This
// keeps each value raw until the typed field reader requests it. In particular
// a JSON object that resembles Serde's private representation of a number
// cannot masquerade as a threshold.
pub(crate) fn tagged(raw: &RawValue, key: &str) -> serde_json::Result<Vec<u8>> {
    let mut fields: std::collections::BTreeMap<String, &RawValue> =
        serde_json::from_str(raw.get())?;
    let tag = fields
        .remove(key)
        .ok_or_else(|| serde_json::Error::custom(format!("missing field {key}")))?;
    let name: String = serde_json::from_str(tag.get())?;
    serde_json::to_vec(&std::collections::BTreeMap::from([(name, fields)]))
}

fn primitive(raw: &RawValue) -> serde_json::Result<Primitive> {
    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case", deny_unknown_fields, remote = "Primitive")]
    enum Command {
        Shell(Shell),
        Codex(Agent),
        Claude(Agent),
        Pi(Agent),
        Decision(Decision),
        Join {
            inputs: Ports,
        },
        Loop {
            #[serde(default)]
            format: DataType,
            max_iterations: u32,
        },
        TextInput {
            value: String,
        },
        JsonInput {
            value: JsonObject,
        },
        FileInput(FileInput),
        TextOutput(ResultOutput),
        JsonOutput(ResultOutput),
        FileOutput(FileOutput),
    }
    Command::deserialize(&mut serde_json::Deserializer::from_slice(&tagged(
        raw, "kind",
    )?))
}
