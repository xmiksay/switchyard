//! Claude Code's stream-json events as [`ChatItem`]s (roadmap Fáze 8, `docs/agents.md`
//! "Zobrazení"): `system/init` → `system`, an `assistant` message's `text` and `tool_use` blocks,
//! a `user` message's `tool_result` blocks, `result` → `turn`. A subagent's events carry the
//! `parent_tool_use_id` of the tool call that started it, so the UI folds them under it.
//! Anything else (`stream_event`, a new event type, thinking blocks) maps to nothing.

use serde_json::Value;

use crate::agent::chat::{self, ChatItem};

/// What the mapping keeps between lines.
#[derive(Debug, Default, Clone)]
pub struct ChatState {
    /// Text blocks without a message id get `t<n>`.
    next_text: u32,
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_owned)
}

/// A tool result's `content`: a string, or blocks whose text is joined.
fn result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(t)) => t.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .map(|b| match b.get("type").and_then(Value::as_str) {
                Some("text") => b
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                Some(other) => format!("[{other}]"),
                None => String::new(),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Some(other) if !other.is_null() => other.to_string(),
        _ => String::new(),
    }
}

/// The chat items of one parsed event. `turn` and `cost` come from the observer (it counts).
pub fn items(
    state: &mut ChatState,
    v: &Value,
    turn: Option<(u32, Option<f64>)>,
    mcp_failed: &[String],
) -> Vec<ChatItem> {
    let parent = s(v, "parent_tool_use_id");
    let blocks = || {
        v.get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    match v.get("type").and_then(Value::as_str) {
        Some("system") if s(v, "subtype").as_deref() == Some("init") => vec![ChatItem::System {
            model: s(v, "model"),
            cli_version: s(v, "claude_code_version"),
            mcp_failed: mcp_failed.to_vec(),
        }],
        Some("assistant") => {
            let message_id = v.get("message").and_then(|m| s(m, "id"));
            let mut out = Vec::new();
            for (i, b) in blocks().iter().enumerate() {
                match b.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        let text = b.get("text").and_then(Value::as_str).unwrap_or("");
                        let id = match &message_id {
                            Some(m) => format!("{}:{i}", chat::cut(m, 128)),
                            None => {
                                state.next_text += 1;
                                format!("t{}", state.next_text)
                            }
                        };
                        for (part, t) in chat::split(text).into_iter().enumerate() {
                            out.push(ChatItem::Text {
                                id: id.clone(),
                                part: part as u32,
                                text: t,
                                parent_tool_use_id: parent.clone(),
                            });
                        }
                    }
                    Some("tool_use") => out.push(ChatItem::ToolUse {
                        id: chat::cut(&s(b, "id").unwrap_or_default(), 128),
                        name: chat::cut(&s(b, "name").unwrap_or_default(), 256),
                        input_preview: chat::preview(
                            &b.get("input").map(Value::to_string).unwrap_or_default(),
                        ),
                        parent_tool_use_id: parent.clone(),
                    }),
                    _ => {}
                }
            }
            out
        }
        Some("user") => blocks()
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
            .map(|b| ChatItem::ToolResult {
                tool_use_id: chat::cut(&s(b, "tool_use_id").unwrap_or_default(), 128),
                is_error: b.get("is_error").and_then(Value::as_bool).unwrap_or(false),
                output_preview: chat::preview(&result_text(b.get("content"))),
                parent_tool_use_id: parent.clone(),
            })
            .collect(),
        Some("result") => {
            let (turn, cost_usd) = turn.unwrap_or((0, None));
            vec![ChatItem::Turn {
                turn,
                subtype: s(v, "subtype").map(|t| chat::cut(&t, 64)),
                is_error: v.get("is_error").and_then(Value::as_bool).unwrap_or(false),
                cost_usd,
                duration_ms: v.get("duration_ms").and_then(Value::as_u64),
            }]
        }
        _ => Vec::new(),
    }
}
