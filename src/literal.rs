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

fn primitive(raw: &RawValue) -> serde_json::Result<Primitive> {
    #[derive(Deserialize)]
    #[serde(
        tag = "kind",
        rename_all = "snake_case",
        deny_unknown_fields,
        remote = "Primitive"
    )]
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
        FileInput(FileInput),
        TextOutput(ResultOutput),
        JsonOutput(ResultOutput),
        FileOutput(FileOutput),
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input<'a> {
        kind: String,
        #[serde(borrow)]
        value: &'a RawValue,
    }
    if let Ok(input) = serde_json::from_str::<Input>(raw.get())
        && input.kind == "json_input"
    {
        return Ok(Primitive::JsonInput {
            value: serde_json::from_str(input.value.get())?,
        });
    }
    // A tagged enum buffers nested JSON as Serde content. Dispatch agents
    // with an example from their original JSON so the example remains exact.
    #[derive(Deserialize)]
    struct Tag<'a> {
        kind: String,
        #[serde(default, borrow)]
        output_example: Option<&'a RawValue>,
    }
    let tag: Tag = serde_json::from_str(raw.get())?;
    if tag.output_example.is_some() {
        let constructor: fn(Agent) -> Primitive = match tag.kind.as_str() {
            "claude" => Primitive::Claude,
            "codex" => Primitive::Codex,
            "pi" => Primitive::Pi,
            _ => {
                return Err(serde::de::Error::custom(
                    "only coding agents have output_example",
                ));
            }
        };
        let mut fields: std::collections::BTreeMap<String, &RawValue> =
            serde_json::from_str(raw.get())?;
        fields.remove("kind");
        return serde_json::from_slice(&serde_json::to_vec(&fields)?).map(constructor);
    }
    Command::deserialize(&mut serde_json::Deserializer::from_str(raw.get()))
}
