//! Claude Code's stream-json events as [`ChatItem`]s (roadmap Fáze 8, `docs/agents.md`
//! "Zobrazení"): `system/init` → `system`, an `assistant` message's `text` and `tool_use` blocks,
//! a `user` message's `tool_result` blocks, `result` → `turn`. A subagent's events carry the
//! `parent_tool_use_id` of the tool call that started it, so the UI folds them under it.
//! Anything else (`stream_event`, a new event type, thinking blocks) maps to nothing.
//!
//! Every line is scrubbed of the run's secrets (`stream_scrub::scrub_line`) before it is handed
//! on; a chat item reads what an event *is* from the raw line and what it *shows* from the
//! scrubbed one ([`items`]).

use serde_json::Value;

use super::stream_scrub::content_blocks;
use crate::agent::chat::{self, ChatItem};
use crate::command::output::CONTAINS_SECRET;

/// What the mapping keeps between lines.
#[derive(Debug, Default, Clone)]
pub struct ChatState {
    /// Text blocks without a message id get `t<n>`.
    next_text: u32,
}

pub(super) fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_owned)
}

/// A CLI-generated name (a subtype, an MCP server's name) as shown: the raw value when scrubbing
/// left it as it was, else hidden whole as [`CONTAINS_SECRET`] — a short secret masked in place
/// inside a known word (`succ***`) would spell it out (as `runtime::agent_result` shows them).
pub(super) fn whole(raw: Option<&str>, shown: Option<&str>) -> Option<String> {
    raw.map(|r| match shown {
        Some(s) if s == r => r.to_owned(),
        _ => CONTAINS_SECRET.to_owned(),
    })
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
/// line — CLI-generated names a short secret masked in place would garble — and everything
/// shown from the `shown` one ([`scrub_line`](super::stream_scrub::scrub_line)), block by block at the same index. A field the
/// raw block has but the shown line lost (a short secret in a key on its path) shows as
/// [`CONTAINS_SECRET`]. `turn` and `cost` come from the observer (it counts); `mcp_failed` are
/// the shown names.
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
    // A shown field of a block, or the marker when the raw block has it but the shown lost it.
    let field = |b: &Value, i: usize, k: &str| -> Option<Value> {
        b.get(k)?;
        Some(
            shown_block(i)
                .and_then(|sb| sb.get(k))
                .cloned()
                .unwrap_or_else(|| Value::String(CONTAINS_SECRET.to_owned())),
        )
    };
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
                        let text = field(b, i, "text");
                        let text = text.as_ref().and_then(Value::as_str).unwrap_or("");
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
                            input_preview: chat::preview(
                                &field(b, i, "input")
                                    .map(|v| v.to_string())
                                    .unwrap_or_default(),
                            ),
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
                output_preview: chat::preview(&result_text(field(b, i, "content").as_ref())),
                parent_tool_use_id: parent.clone(),
            })
            .collect(),
        Some("result") => {
            let (turn, cost_usd) = turn.unwrap_or((0, None));
            vec![ChatItem::Turn {
                turn,
                subtype: whole(
                    raw.get("subtype").and_then(Value::as_str),
                    shown.get("subtype").and_then(Value::as_str),
                )
                .map(|t| chat::cut(&t, 64)),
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
    use crate::agent::runtime::stream_scrub::scrub_line;
    use crate::command::output::Scrub;

    fn chat(raw: Value, scrub: &Scrub) -> Vec<ChatItem> {
        let shown: Value = serde_json::from_str(&scrub_line(&raw.to_string(), scrub)).unwrap();
        items(
            &mut ChatState::default(),
            &raw,
            &shown,
            Some((1, None)),
            &[],
        )
    }

    #[test]
    fn a_short_secret_in_a_type_or_key_neither_garbles_nor_reveals_an_item() {
        // `ist` garbles `assistant`, `ext` the block type and key `text`, `ool` `tool_use`.
        let scrub = Scrub::new(["ist", "ext", "ool"]);
        let raw = json!({"type": "assistant", "message": {"id": "m1", "content": [
            {"type": "text", "text": "hello"},
            {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "ls"}},
        ]}});
        let items = chat(raw, &scrub);
        assert!(
            matches!(&items[..], [ChatItem::Text { text, .. }, ChatItem::ToolUse { name, input_preview, .. }]
                if text == CONTAINS_SECRET && name == "Bash" && input_preview.contains("ls")),
            "{items:?}"
        );
    }

    #[test]
    fn the_hidden_text_shows_as_the_marker_and_is_error_comes_raw() {
        let scrub = Scrub::new(["pw42", "rue", "ult"]);
        let raw = json!({"type": "assistant", "message": {"content": [
            {"type": "text", "text": "the password is pw42"},
        ]}});
        assert!(
            matches!(&chat(raw, &scrub)[..], [ChatItem::Text { text, .. }] if text == CONTAINS_SECRET)
        );
        let raw = json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "t", "is_error": true, "content": "pw42"},
        ]}});
        assert!(matches!(
            &chat(raw, &scrub)[..],
            [ChatItem::ToolResult { is_error: true, output_preview, .. }] if output_preview == CONTAINS_SECRET
        ));
        let raw = json!({"type": "result", "subtype": "success", "is_error": true, "result": "x"});
        assert!(matches!(
            &chat(raw, &scrub)[..],
            [ChatItem::Turn {
                turn: 1,
                is_error: true,
                ..
            }]
        ));
    }
}
