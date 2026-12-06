//! Claude Code's stream-json protocol (`--input-format stream-json --output-format
//! stream-json`), the one the VS Code extension and the Agent SDK speak. One JSON object per
//! line each way. Only what the chat shows is parsed; anything else is [`Event::Other`].

use serde_json::{Value, json};

/// Arguments for `claude` in chat mode. `resume`: continue a saved session.
pub fn claude_args(resume: Option<&str>, model: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = ["-p", "--output-format", "stream-json", "--verbose", "--input-format", "stream-json", "--include-partial-messages", "--permission-prompt-tool=stdio"]
        .map(str::to_string)
        .to_vec();
    if let Some(id) = resume.filter(|id| safe_arg(id)) {
        a.extend(["--resume".into(), id.into()]);
    }
    if let Some(m) = model.filter(|m| safe_arg(m)) {
        a.extend(["--model".into(), m.into()]);
    }
    a
}

/// Session ids and model names only: they may end up in a remote shell command line.
fn safe_arg(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Text(String),
    ToolUse { id: String, name: String, input: Value },
}

/// A slash command (`/compact`, a skill…) from the `initialize` answer.
#[derive(Clone, Debug, PartialEq)]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
    pub argument_hint: String,
}

/// A model the account can pick (`value` goes to `set_model` / `--model`).
#[derive(Clone, Debug, PartialEq)]
pub struct ModelInfo {
    pub value: String,
    pub display_name: String,
    pub description: String,
    /// Full id (`claude-opus-5-5`).
    pub resolved: String,
}

/// A subscription window from `rate_limit_event`: used % and reset time (unix secs).
pub type Window = (f32, i64);

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Init { session_id: String, model: String, cwd: String, permission_mode: String, slash_commands: Vec<String> },
    /// Answer to our `initialize`: arrives right away, before any message (the `init` event only
    /// comes with the first turn), so the composer can list commands and models at once.
    Ready { commands: Vec<SlashCommand>, models: Vec<ModelInfo>, permission_mode: String },
    /// Streamed answer text (`stream_event` / `text_delta`).
    TextDelta(String),
    /// A finished assistant message (text and tool calls; thinking is skipped).
    Assistant { blocks: Vec<Block>, subagent: bool },
    ToolResult { tool_use_id: String, content: String, is_error: bool },
    /// Claude asks whether it may run a tool; answer with [`permission_reply`].
    Permission { request_id: String, tool: String, input: Value, description: String, tool_use_id: String },
    RateLimit { five_hour: Option<Window>, seven_day: Option<Window> },
    /// End of a turn.
    Result { session_id: String, is_error: bool, cost_usd: f64, text: String },
    /// Not on the wire: the last lines the process wrote to stderr, sent just before
    /// [`Event::Closed`] (e.g. why ssh couldn't log in, or claude's own error).
    Stderr(String),
    /// Not on the wire: the process ended (stdout closed), with its exit code.
    Closed(Option<i32>),
    Other,
}

pub fn parse_line(line: &str) -> Event {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return Event::Other };
    let s = |p: &str| v.pointer(p).and_then(Value::as_str).unwrap_or_default().to_string();
    match (v["type"].as_str(), v["subtype"].as_str()) {
        (Some("system"), Some("init")) => Event::Init {
            session_id: s("/session_id"),
            model: s("/model"),
            cwd: s("/cwd"),
            permission_mode: s("/permissionMode"),
            slash_commands: v["slash_commands"].as_array().map(|a| a.iter().filter_map(|c| c.as_str().map(str::to_string)).collect()).unwrap_or_default(),
        },
        (Some("stream_event"), _) if v.pointer("/event/delta/type").and_then(Value::as_str) == Some("text_delta") && v["parent_tool_use_id"].is_null() => {
            Event::TextDelta(s("/event/delta/text"))
        }
        (Some("assistant"), _) => {
            let blocks = content(&v)
                .iter()
                .filter_map(|b| match b["type"].as_str()? {
                    "text" => Some(Block::Text(b["text"].as_str()?.to_string())),
                    "tool_use" => Some(Block::ToolUse { id: b["id"].as_str()?.into(), name: b["name"].as_str()?.into(), input: b["input"].clone() }),
                    _ => None,
                })
                .collect();
            Event::Assistant { blocks, subagent: !v["parent_tool_use_id"].is_null() }
        }
        (Some("user"), _) => match content(&v).iter().find(|b| b["type"] == "tool_result") {
            Some(b) => Event::ToolResult { tool_use_id: b["tool_use_id"].as_str().unwrap_or_default().into(), content: result_text(&b["content"]), is_error: b["is_error"] == true },
            None => Event::Other,
        },
        (Some("control_request"), _) if v.pointer("/request/subtype").and_then(Value::as_str) == Some("can_use_tool") => Event::Permission {
            request_id: s("/request_id"),
            tool: s("/request/tool_name"),
            input: v.pointer("/request/input").cloned().unwrap_or(Value::Null),
            description: s("/request/description"),
            tool_use_id: s("/request/tool_use_id"),
        },
        (Some("control_response"), _) if v.pointer("/response/response/commands").is_some_and(Value::is_array) => {
            let r = &v["response"]["response"];
            let list = |k: &str| r[k].as_array().cloned().unwrap_or_default();
            let st = |x: &Value, k: &str| x[k].as_str().unwrap_or_default().to_string();
            Event::Ready {
                commands: list("commands")
                    .iter()
                    .filter(|c| c["name"].is_string())
                    .map(|c| SlashCommand { name: st(c, "name"), description: st(c, "description"), argument_hint: st(c, "argumentHint") })
                    .collect(),
                models: list("models")
                    .iter()
                    .filter(|m| m["value"].is_string())
                    .map(|m| ModelInfo { value: st(m, "value"), display_name: st(m, "displayName"), description: st(m, "description"), resolved: st(m, "resolvedModel") })
                    .collect(),
                permission_mode: st(r, "current_permission_mode"),
            }
        }
        (Some("rate_limit_event"), _) => {
            let w = |name: &str| {
                let w = v.pointer(&format!("/rate_limit_info/unifiedWindows/{name}"))?;
                Some(((w["utilization"].as_f64()? * 100.) as f32, w["resetsAt"].as_i64().unwrap_or(0)))
            };
            Event::RateLimit { five_hour: w("five_hour"), seven_day: w("seven_day") }
        }
        (Some("result"), _) => Event::Result { session_id: s("/session_id"), is_error: v["is_error"] == true, cost_usd: v["total_cost_usd"].as_f64().unwrap_or(0.), text: s("/result") },
        _ => Event::Other,
    }
}

fn content(v: &Value) -> Vec<Value> {
    v.pointer("/message/content").and_then(Value::as_array).cloned().unwrap_or_default()
}

/// Tool results are a string or a list of text blocks.
fn result_text(c: &Value) -> String {
    match c {
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().filter_map(|i| i["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// An image to send: media type (`image/png`) and base64 data.
pub struct Image {
    pub media_type: String,
    pub base64: String,
}

/// A user message line: text plus pasted images.
pub fn user_message(text: &str, images: &[Image]) -> String {
    let mut blocks: Vec<Value> = images.iter().map(|i| json!({"type": "image", "source": {"type": "base64", "media_type": i.media_type, "data": i.base64}})).collect();
    if !text.is_empty() {
        blocks.push(json!({"type": "text", "text": text}));
    }
    json!({"type": "user", "message": {"role": "user", "content": blocks}}).to_string()
}

/// A request from us to Claude (`initialize`, `interrupt`, `set_model`…).
pub fn control_request(request_id: &str, request: Value) -> String {
    json!({"type": "control_request", "request_id": request_id, "request": request}).to_string()
}

pub fn initialize(request_id: &str) -> String {
    control_request(request_id, json!({"subtype": "initialize"}))
}

pub fn interrupt(request_id: &str) -> String {
    control_request(request_id, json!({"subtype": "interrupt"}))
}

pub fn set_model(request_id: &str, model: &str) -> String {
    control_request(request_id, json!({"subtype": "set_model", "model": model}))
}

/// `default` (ask), `acceptEdits`, `plan` or `bypassPermissions`.
pub fn set_permission_mode(request_id: &str, mode: &str) -> String {
    control_request(request_id, json!({"subtype": "set_permission_mode", "mode": mode}))
}

/// Answer to [`Event::Permission`]: allow with the tool's input as asked, or deny with a reason
/// Claude reads.
pub fn permission_reply(request_id: &str, allow: bool, input: &Value) -> String {
    let response = if allow { json!({"behavior": "allow", "updatedInput": input}) } else { json!({"behavior": "deny", "message": "The user denied this action."}) };
    json!({"type": "control_response", "response": {"subtype": "success", "request_id": request_id, "response": response}}).to_string()
}
