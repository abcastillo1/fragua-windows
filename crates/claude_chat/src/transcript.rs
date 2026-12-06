//! What the chat page shows: the conversation folded from protocol events (live) or from a
//! saved session file (`~/.claude/projects/<dir>/<id>.jsonl`, for `--resume`).

use serde_json::Value;

use crate::protocol::{Block, Event};

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    User { text: String, images: usize },
    Assistant { text: String },
    Tool { id: String, name: String, summary: String, input: Value, result: Option<String>, is_error: bool },
    Permission { request_id: String, tool: String, summary: String, input: Value, answer: Option<bool> },
    Error(String),
}

#[derive(Clone, Debug, Default)]
pub struct Transcript {
    pub items: Vec<Item>,
    pub session_id: String,
    pub model: String,
    /// A turn is running (from sending a message until its `result`).
    pub busy: bool,
    pub cost_usd: f64,
    /// The last assistant item is still being streamed (deltas), not final yet.
    streaming: bool,
    /// What the process last wrote to stderr, shown if it closes unexpectedly.
    stderr: String,
}

impl Transcript {
    /// The user sent a message: shown at once, the turn starts.
    pub fn push_user(&mut self, text: &str, images: usize) {
        self.items.push(Item::User { text: text.to_string(), images });
        self.busy = true;
        self.streaming = false;
    }

    /// Fold one event in. Returns whether anything visible changed.
    pub fn apply(&mut self, event: Event) -> bool {
        match event {
            Event::Init { session_id, model, .. } => {
                self.session_id = session_id;
                self.model = model;
            }
            Event::TextDelta(t) => match self.items.last_mut() {
                Some(Item::Assistant { text }) if self.streaming => text.push_str(&t),
                _ => {
                    self.items.push(Item::Assistant { text: t });
                    self.streaming = true;
                }
            },
            // Subagents' own messages stay inside their Task tool row.
            Event::Assistant { subagent: true, .. } => return false,
            Event::Assistant { blocks, .. } => {
                for b in blocks {
                    match b {
                        // The final text replaces what was streamed for it.
                        Block::Text(t) => match self.items.last_mut() {
                            Some(Item::Assistant { text }) if self.streaming => *text = t,
                            _ => self.items.push(Item::Assistant { text: t }),
                        },
                        Block::ToolUse { id, name, input } => {
                            let summary = tool_summary(&input);
                            self.items.push(Item::Tool { id, name, summary, input, result: None, is_error: false });
                        }
                    }
                    self.streaming = false;
                }
            }
            Event::ToolResult { tool_use_id, content, is_error } => {
                let Some(Item::Tool { result, is_error: e, .. }) = self.items.iter_mut().rev().find(|i| matches!(i, Item::Tool { id, .. } if *id == tool_use_id)) else { return false };
                *result = Some(content);
                *e = is_error;
            }
            Event::Permission { request_id, tool, input, .. } => {
                let summary = tool_summary(&input);
                self.items.push(Item::Permission { request_id, tool, summary, input, answer: None });
            }
            Event::Result { session_id, is_error, cost_usd, text } => {
                self.busy = false;
                self.streaming = false;
                self.cost_usd += cost_usd;
                if !session_id.is_empty() {
                    self.session_id = session_id;
                }
                if is_error {
                    self.items.push(Item::Error(if text.is_empty() { "Claude stopped with an error.".into() } else { text }));
                }
            }
            Event::Stderr(text) => {
                self.stderr = text;
                return false;
            }
            Event::Closed(code) => {
                let was_busy = std::mem::take(&mut self.busy);
                self.streaming = false;
                let stderr = std::mem::take(&mut self.stderr);
                if was_busy || code.is_some_and(|c| c != 0) {
                    let mut msg = format!("Claude se cerró{}.", code.map(|c| format!(" (código {c})")).unwrap_or_default());
                    if !stderr.trim().is_empty() {
                        msg.push('\n');
                        msg.push_str(stderr.trim());
                    }
                    self.items.push(Item::Error(msg));
                }
            }
            Event::RateLimit { .. } | Event::Ready { .. } | Event::Other => return false,
        }
        true
    }

    /// The permission request still waiting for an answer, if any.
    pub fn pending_permission(&self) -> Option<(&str, &Value)> {
        self.items.iter().rev().find_map(|i| match i {
            Item::Permission { request_id, input, answer: None, .. } => Some((request_id.as_str(), input)),
            _ => None,
        })
    }

    pub fn answer_permission(&mut self, request_id: &str, allow: bool) {
        for i in self.items.iter_mut() {
            if let Item::Permission { request_id: r, answer, .. } = i {
                if r == request_id {
                    *answer = Some(allow);
                }
            }
        }
    }

    /// The conversation of a saved session file, to show before resuming it.
    pub fn from_saved(text: &str) -> Transcript {
        let mut t = Transcript::default();
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
            if v["isSidechain"] == true || v["isMeta"] == true {
                continue;
            }
            if t.session_id.is_empty() {
                if let Some(id) = v["sessionId"].as_str() {
                    t.session_id = id.to_string();
                }
            }
            match v["type"].as_str() {
                Some("user") => {
                    let c = &v["message"]["content"];
                    match c {
                        Value::String(s) if is_prompt(s) => t.items.push(Item::User { text: s.clone(), images: 0 }),
                        Value::Array(blocks) => {
                            if blocks.iter().any(|b| b["type"] == "tool_result") {
                                t.apply(crate::protocol::parse_line(line));
                            } else {
                                let text: Vec<&str> = blocks.iter().filter_map(|b| b["text"].as_str()).filter(|s| is_prompt(s)).collect();
                                let images = blocks.iter().filter(|b| b["type"] == "image").count();
                                if !text.is_empty() || images > 0 {
                                    t.items.push(Item::User { text: text.join("\n"), images });
                                }
                            }
                        }
                        _ => {}
                    }
                }
                Some("assistant") => {
                    t.apply(crate::protocol::parse_line(line));
                }
                _ => {}
            }
        }
        t.busy = false;
        t
    }
}

/// Real prompts only: not command echoes, reminders or caveats Claude stores as user lines.
fn is_prompt(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty() && !s.starts_with('<') && !s.starts_with("Caveat:")
}

/// "lib.rs", "cargo test", "fn main" — what a tool row says next to the tool's name.
pub fn tool_summary(input: &Value) -> String {
    let s = |k: &str| input.get(k).and_then(Value::as_str).map(str::trim).filter(|x| !x.is_empty());
    let file = |k: &str| s(k).map(|p| p.rsplit(['/', '\\']).next().unwrap_or(p).to_string());
    let detail = file("file_path")
        .or_else(|| file("notebook_path"))
        .or_else(|| s("description").map(str::to_string))
        .or_else(|| s("command").map(str::to_string))
        .or_else(|| s("pattern").map(str::to_string))
        .or_else(|| s("url").map(str::to_string))
        .or_else(|| s("query").map(str::to_string))
        .or_else(|| s("prompt").map(str::to_string))
        .unwrap_or_default();
    let one = detail.lines().next().unwrap_or_default().trim();
    if one.chars().count() > 80 { format!("{}…", one.chars().take(80).collect::<String>()) } else { one.to_string() }
}
