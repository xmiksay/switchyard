//! Claude Code's stream-json events as [`ChatItem`]s (roadmap Fáze 8, `docs/agents.md`
//! "Zobrazení"): `system/init` → `system`, an `assistant` message's `text` and `tool_use` blocks,
//! a `user` message's `tool_result` blocks, `result` → `turn`. A subagent's events carry the
//! `parent_tool_use_id` of the tool call that started it, so the UI folds them under it.
//! Anything else (`stream_event`, a new event type, thinking blocks) maps to nothing.
//!
//! Every line has the run's secrets masked (`command::output::mask_text`) before it is handed
//! on; a chat item reads what an event *is* from the raw line and what it *shows* from the
//! masked one ([`items`]).

use serde_json::Value;

use crate::agent::chat::{self, ChatItem};
use crate::command::output::MASK;

/// What the mapping keeps between lines.
#[derive(Debug, Default, Clone)]
pub struct ChatState {
    /// Text blocks without a message id get `t<n>`.
    next_text: u32,
}

pub(super) fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_owned)
}

fn content_blocks(v: &Value) -> Option<&Vec<Value>> {
    v.get("message")?.get("content")?.as_array()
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

/// The chat items of one event: what it is (event and block types, `is_error`) from the `raw`
/// line and everything shown from the masked `shown` one, block by block at the same index (a
/// field masking lost shows empty). When masking broke the whole line (`shown` is `null`: a
/// secret across its structure, a number's digits), every text, tool input, tool result and the
/// turn's subtype shows `***` — as the turn's report does (`stream::turn_report`). `turn` and
/// `cost` come from the observer (it counts); `mcp_failed` are the shown names.
pub fn items(
    state: &mut ChatState,
    raw: &Value,
    shown: &Value,
    turn: Option<(u32, Option<f64>)>,
    mcp_failed: &[String],
) -> Vec<ChatItem> {
    let parent = s(shown, "parent_tool_use_id");
    let raw_blocks = || content_blocks(raw).cloned().unwrap_or_default();
    let shown_block = |i: usize| shown.pointer(&format!("/message/content/{i}"));
    let field = |i: usize, k: &str| -> Option<Value> { shown_block(i)?.get(k).cloned() };
    let broken = shown.is_null();
    match raw.get("type").and_then(Value::as_str) {
        Some("system") if s(raw, "subtype").as_deref() == Some("init") => vec![ChatItem::System {
            model: s(shown, "model"),
            cli_version: s(shown, "claude_code_version"),
            mcp_failed: mcp_failed.to_vec(),
        }],
        Some("assistant") => {
            let message_id = shown.get("message").and_then(|m| s(m, "id"));
            let mut out = Vec::new();
            for (i, b) in raw_blocks().iter().enumerate() {
                match b.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        let text = field(i, "text");
                        let text = text.as_ref().and_then(Value::as_str);
                        let text = text.unwrap_or(if broken { MASK } else { "" });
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
                    Some("tool_use") => {
                        let sb = shown_block(i);
                        let get = |k: &str| sb.and_then(|sb| s(sb, k)).unwrap_or_default();
                        out.push(ChatItem::ToolUse {
                            id: chat::cut(&get("id"), 128),
                            name: chat::cut(&get("name"), 256),
                            input_preview: match field(i, "input") {
                                Some(v) => chat::preview(&v.to_string()),
                                None if broken => MASK.to_owned(),
                                None => String::new(),
                            },
                            parent_tool_use_id: parent.clone(),
                        });
                    }
                    _ => {}
                }
            }
            out
        }
        Some("user") => raw_blocks()
            .iter()
            .enumerate()
            .filter(|(_, b)| b.get("type").and_then(Value::as_str) == Some("tool_result"))
            .map(|(i, b)| ChatItem::ToolResult {
                tool_use_id: chat::cut(
                    &shown_block(i)
                        .and_then(|sb| s(sb, "tool_use_id"))
                        .unwrap_or_default(),
                    128,
                ),
                is_error: b.get("is_error").and_then(Value::as_bool).unwrap_or(false),
                output_preview: if broken {
                    MASK.to_owned()
                } else {
                    chat::preview(&result_text(field(i, "content").as_ref()))
                },
                parent_tool_use_id: parent.clone(),
            })
            .collect(),
        Some("result") => {
            let (turn, cost_usd) = turn.unwrap_or((0, None));
            vec![ChatItem::Turn {
                turn,
                subtype: s(raw, "subtype").map(|_| {
                    let shown = s(shown, "subtype").unwrap_or_else(|| MASK.to_owned());
                    chat::cut(&shown, 64)
                }),
                is_error: raw
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                cost_usd,
                duration_ms: shown.get("duration_ms").and_then(Value::as_u64),
            }]
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::command::output::mask_text;

    fn chat(raw: Value, secrets: &[&str]) -> Vec<ChatItem> {
        let shown: Value = serde_json::from_str(&mask_text(&raw.to_string(), secrets)).unwrap();
        items(
            &mut ChatState::default(),
            &raw,
            &shown,
            Some((1, None)),
            &[],
        )
    }

    #[test]
    fn a_long_secret_is_masked_in_place_and_a_short_one_or_a_number_never() {
        // #72: `pw42` and `443` are no secrets masking finds; `hunter2-long` is.
        let secrets = ["pw42", "443", "hunter2-long"];
        let raw = json!({"type": "assistant", "message": {"id": "m1", "content": [
            {"type": "text", "text": "pw42 on port 443 with hunter2-long"},
            {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "echo hunter2-long"}},
        ]}});
        let items = chat(raw, &secrets);
        assert!(
            matches!(&items[..], [ChatItem::Text { text, .. }, ChatItem::ToolUse { name, input_preview, .. }]
                if text == "pw42 on port 443 with ***" && name == "Bash" && input_preview.contains("echo ***")),
            "{items:?}"
        );
    }

    #[test]
    fn a_tool_result_and_a_turn_show_the_masked_line_and_is_error_comes_raw() {
        let raw = json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "t", "is_error": true, "content": "hunter2-long"},
        ]}});
        assert!(matches!(
            &chat(raw, &["hunter2-long"])[..],
            [ChatItem::ToolResult { is_error: true, output_preview, .. }] if output_preview == "***"
        ));
        let raw = json!({"type": "result", "subtype": "success", "is_error": true, "result": "x"});
        assert!(matches!(
            &chat(raw, &[])[..],
            [ChatItem::Turn {
                turn: 1,
                is_error: true,
                subtype: Some(t),
                ..
            }] if t == "success"
        ));
    }

    #[test]
    fn a_line_masking_broke_shows_the_mask_never_an_empty_field() {
        // A long secret inside a number: the masked line is no JSON (`shown` is `null`).
        let raw = json!({"type": "assistant", "message": {"content": [
            {"type": "text", "text": "hi"},
            {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"n": 1}},
        ]}});
        let items = items(&mut ChatState::default(), &raw, &Value::Null, None, &[]);
        assert!(
            matches!(&items[..], [ChatItem::Text { text, .. }, ChatItem::ToolUse { input_preview, .. }]
                if text == MASK && input_preview == MASK),
            "{items:?}"
        );
        let raw = json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "t1", "content": "out"},
        ]}});
        let out = super::items(&mut ChatState::default(), &raw, &Value::Null, None, &[]);
        assert!(
            matches!(&out[..], [ChatItem::ToolResult { output_preview, .. }] if output_preview == MASK)
        );
        let raw = json!({"type": "result", "subtype": "error_during_execution", "result": "x"});
        let out = super::items(&mut ChatState::default(), &raw, &Value::Null, None, &[]);
        assert!(
            matches!(&out[..], [ChatItem::Turn { subtype: Some(t), .. }] if t == MASK),
            "{out:?}"
        );
    }
}
