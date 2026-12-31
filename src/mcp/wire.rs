//! MCP's two stdio lifecycles. Only a legacy initialize changes session
//! state. Modern requests carry all required metadata independently.
use super::{Options, envelope};
use serde_json::{Value, json, value::RawValue};
use weave::document;

use super::tools::{Reply, Tool, failure};

const MODERN: &str = "2026-07-28";
const LEGACY: &str = "2025-11-25";
const JUNE: &str = "2025-06-18";
const VERSIONS: [&str; 3] = [MODERN, LEGACY, JUNE];
const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const CAPS: &str = "io.modelcontextprotocol/clientCapabilities";
const INFO: &str = "io.modelcontextprotocol/serverInfo";
pub const MAX_RESULT: usize = 512 * 1024;

#[derive(Default)]
pub enum Session {
    #[default]
    Start,
    Initializing,
    Ready,
}

pub enum Message {
    Ignore,
    Cancel(Value),
    Send(Value),
    Call {
        id: Value,
        modern: bool,
        tool: Tool,
        args: Box<RawValue>,
        progress: Option<Value>,
    },
}

pub fn progress(token: &Value, sequence: u32, message: String) -> Value {
    json!({"jsonrpc":"2.0","method":"notifications/progress",
        "params":{"progressToken":token,"progress":sequence,"message":message}})
}

fn server() -> Value {
    json!({"name":"weave","version":env!("CARGO_PKG_VERSION")})
}

pub fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn success(id: &Value, modern: bool, mut result: Value) -> Value {
    if modern {
        result["resultType"] = json!("complete");
        result["_meta"] = json!({(INFO):server()});
    }
    json!({"jsonrpc":"2.0","id":id,"result":result})
}

pub fn tool_result(id: &Value, modern: bool, reply: Reply) -> Value {
    let (value, is_error) = match reply {
        Ok(v) => (v, false),
        Err(v) => (v, true),
    };
    let text = value.to_string();
    if text.len() > MAX_RESULT {
        return tool_result(
            id,
            modern,
            Err(failure(
                "result_limit",
                "Result exceeds 512 KiB.",
                "Request a smaller page or inspect the workflow locally.",
            )),
        );
    }
    success(
        id,
        modern,
        json!({"content":[{"type":"text","text":text}],
        "structuredContent":value,"isError":is_error}),
    )
}

fn valid_id(value: &Value) -> bool {
    value.is_i64() || value.is_u64() || value.as_str().is_some_and(|s| s.len() <= 1024)
}

impl Session {
    pub fn decode(&mut self, line: &[u8], options: &Options) -> Message {
        let invalid = || Message::Send(error(&Value::Null, -32600, "Invalid request"));
        let envelope::Frame { mut rpc, args } = match envelope::parse(line) {
            Ok(frame) => frame,
            Err(-32700) => return Message::Send(error(&Value::Null, -32700, "Parse error")),
            Err(_) => return invalid(),
        };
        if rpc["jsonrpc"] != "2.0"
            || !rpc["method"].is_string()
            || rpc.get("result").is_some()
            || rpc.get("error").is_some()
        {
            let id = rpc
                .get("id")
                .filter(|id| valid_id(id))
                .unwrap_or(&Value::Null);
            return Message::Send(error(id, -32600, "Invalid request"));
        }
        let params = rpc
            .get_mut("params")
            .map(Value::take)
            .unwrap_or_else(|| json!({}));
        let method = rpc["method"].as_str().unwrap();
        let Some(id) = rpc.get("id") else {
            return match method {
                "notifications/initialized"
                    if matches!(self, Self::Initializing) && params.is_object() =>
                {
                    *self = Self::Ready;
                    Message::Ignore
                }
                "notifications/cancelled"
                    if valid_id(&params["requestId"])
                        && params.get("_meta").is_none_or(Value::is_object)
                        && params.get("reason").is_none_or(Value::is_string) =>
                {
                    Message::Cancel(params["requestId"].clone())
                }
                _ => Message::Ignore,
            };
        };
        if !valid_id(id) {
            return invalid();
        }
        let bad = || Message::Send(error(id, -32602, "Invalid params"));
        if !params.is_object() || params.get("_meta").is_some_and(|m| !m.is_object()) {
            return bad();
        }
        let meta = &params["_meta"];
        let modern = meta.get(VERSION).is_some() || meta.get(CAPS).is_some();
        if modern {
            let Some(version) = meta[VERSION].as_str() else {
                return bad();
            };
            if !meta[CAPS].is_object() {
                return bad();
            }
            if version != MODERN {
                let mut result = error(id, -32022, "Unsupported protocol version");
                result["error"]["data"] = json!({"requested":version,"supported":VERSIONS});
                return Message::Send(result);
            }
        } else if method == "initialize" {
            if !matches!(self, Self::Start) {
                return Message::Send(error(id, -32600, "Already initialized"));
            }
            let Some(version) = params["protocolVersion"].as_str() else {
                return bad();
            };
            if !params["capabilities"].is_object()
                || !params["clientInfo"]["name"].is_string()
                || !params["clientInfo"]["version"].is_string()
            {
                return bad();
            }
            *self = Self::Initializing;
            return Message::Send(success(
                id,
                false,
                json!({
                    "protocolVersion":if version==JUNE {JUNE} else {LEGACY},
                    "serverInfo":server(),"capabilities":{"tools":{}}
                }),
            ));
        } else if method == "ping" {
            return Message::Send(success(id, false, json!({})));
        } else if !matches!(self, Self::Ready) {
            return bad();
        }
        let result = match method {
            "server/discover" if modern => json!({"supportedVersions":VERSIONS,
                "capabilities":{"tools":{}},"ttlMs":0,"cacheScope":"private"}),
            "tools/list" => {
                if params.get("cursor").is_some() {
                    return bad();
                }
                let mut result = json!({"tools":Tool::list(options)});
                if modern {
                    result["ttlMs"] = json!(0);
                    result["cacheScope"] = json!("private");
                }
                result
            }
            "tools/call" => {
                let Some(tool) = params["name"]
                    .as_str()
                    .and_then(|name| Tool::named(name, options))
                else {
                    return bad();
                };
                let args = if let Some(raw) = args {
                    if !raw.get().starts_with('{') {
                        return bad();
                    }
                    // Edit's strict typed reader checks duplicate fields and uses
                    // document::parse for the individual v1 arrays and literals.
                    if !matches!(tool, Tool::Propose) && document::check_json(raw.get()).is_err() {
                        return invalid();
                    }
                    raw.to_owned()
                } else {
                    RawValue::from_string("{}".into()).unwrap()
                };
                let progress = meta.get("progressToken").cloned();
                if progress.as_ref().is_some_and(|p| !valid_id(p)) || params.get("task").is_some() {
                    return bad();
                }
                return Message::Call {
                    progress,
                    id: id.clone(),
                    modern,
                    tool,
                    args,
                };
            }
            _ => return Message::Send(error(id, -32601, "Method not found")),
        };
        Message::Send(success(id, modern, result))
    }
}
