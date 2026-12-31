//! Keep the argument object opaque until the tool reads it. In particular,
//! a v1 literal has its own depth limit and must not pass through Value.
use std::fmt;

use serde::de::{Deserializer, Error, MapAccess, Visitor};
use serde_json::{Map, Value, value::RawValue};
use weave::document;

pub struct Frame<'a> {
    pub rpc: Value,
    pub args: Option<&'a RawValue>,
}

/// Parse syntax first so malformed bytes and malformed requests retain
/// distinct JSON-RPC error codes.
pub fn parse(line: &[u8]) -> Result<Frame<'_>, i32> {
    let raw = serde_json::from_slice::<&RawValue>(line).map_err(|_| -32700)?;
    Object::Request.fields(raw).map_err(|_| -32600)
}

enum Object {
    Request,
    Params,
}

impl Object {
    fn fields(self, raw: &RawValue) -> serde_json::Result<Frame<'_>> {
        serde_json::Deserializer::from_str(raw.get()).deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Object {
    type Value = Frame<'de>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an unambiguous JSON-RPC object")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
        let mut rpc = Map::new();
        let mut args = None;
        while let Some((key, raw)) = map.next_entry::<String, &'de RawValue>()? {
            if rpc.contains_key(&key) {
                return Err(M::Error::custom("duplicate request key"));
            }
            let value = match (&self, key.as_str()) {
                (Object::Request, "params") if raw.get().starts_with('{') => {
                    let frame = Object::Params.fields(raw).map_err(M::Error::custom)?;
                    args = frame.args;
                    frame.rpc
                }
                (Object::Params, "arguments") => {
                    args = Some(raw);
                    Value::Null
                }
                (_, "id" | "requestId") if raw.get().starts_with('{') => Value::Null,
                _ => {
                    document::check_json(raw.get()).map_err(M::Error::custom)?;
                    serde_json::from_str(raw.get()).map_err(M::Error::custom)?
                }
            };
            rpc.insert(key, value);
        }
        Ok(Frame {
            rpc: Value::Object(rpc),
            args,
        })
    }
}
