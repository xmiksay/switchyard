//! Claude Code's stream-json events as [`ChatItem`]s (roadmap Fáze 8, `docs/agents.md`
//! "Zobrazení"): `system/init` → `system`, an `assistant` message's `text` and `tool_use` blocks,
//! a `user` message's `tool_result` blocks, `result` → `turn`. A subagent's events carry the
//! `parent_tool_use_id` of the tool call that started it, so the UI folds them under it.
//! Anything else (`stream_event`, a new event type, thinking blocks) maps to nothing.
//!
//! Every line is scrubbed of the run's secrets ([`scrub_line`]) before its chat items are made
//! or it is handed on: the transcript hides a field holding a short secret whole, as the run's
//! inputs do. The observer reads exact values (session id, cost) from the raw line (`stream`).

use serde_json::Value;

use crate::agent::chat::{self, ChatItem};
use crate::command::output::{CONTAINS_SECRET, MASK, Scrub};

/// One stream-json line without the run's secrets, before it is stored or shown: every long
/// secret masked where it occurs; a short one (`command::output::SHORT_SECRET_BYTES`) hides
/// whole the free-text field it is in ([`free_text`]: text, thinking, tool input and output, the
/// answer), never `***` inside text whose rest the reader may know. Anywhere else (a structural
/// value, `structured_output`) a short secret is masked in place, so the line keeps its shape
/// (the observer reads exact values from the raw line instead); a line that is no
/// JSON is hidden whole.
pub fn scrub_line(line: &str, scrub: &Scrub) -> String {
    let masked = scrub.mask_long(line);
    if !scrub.has_short(&masked) {
        return masked;
    }
    let Ok(mut v) = serde_json::from_str::<Value>(&masked) else {
        return CONTAINS_SECRET.to_owned();
    };
    let hidden: Vec<String> = free_text(&v)
        .into_iter()
        .filter(|p| v.pointer(p).is_some_and(|f| holds_short(f, scrub)))
        .collect();
    // The rest in place first, so the marker itself is never masked.
    mask_short(&mut v, scrub);
    for p in hidden {
        if let Some(f) = v.pointer_mut(&p) {
            *f = Value::String(CONTAINS_SECRET.to_owned());
        }
    }
    v.to_string()
}

/// The JSON pointers of a line's free-text fields: each content block's text, thinking, tool
/// input or tool result, a message whose `content` is one string, the CLI's top-level copy of a
/// tool's output (`tool_use_result`) and a `result` event's answer.
fn free_text(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if v.get("type").and_then(Value::as_str) == Some("result") {
        out.push("/result".to_owned());
    }
    if v.get("tool_use_result").is_some() {
        out.push("/tool_use_result".to_owned());
    }
    if v.pointer("/message/content").is_some_and(Value::is_string) {
        out.push("/message/content".to_owned());
    }
    for (i, b) in content_blocks(v).into_iter().flatten().enumerate() {
        let field = match b.get("type").and_then(Value::as_str) {
            Some("text") => "text",
            Some("thinking") => "thinking",
            Some("tool_use") => "input",
            Some("tool_result") => "content",
            _ => continue,
        };
        out.push(format!("/message/content/{i}/{field}"));
    }
    out
}

fn content_blocks(v: &Value) -> Option<&Vec<Value>> {
    v.get("message")?.get("content")?.as_array()
}

/// Whether any string, key, number or boolean in `v` holds a short secret.
fn holds_short(v: &Value, scrub: &Scrub) -> bool {
    match v {
        Value::String(s) => scrub.has_short(s),
        Value::Array(items) => items.iter().any(|i| holds_short(i, scrub)),
        Value::Object(map) => map
            .iter()
            .any(|(k, v)| scrub.has_short(k) || holds_short(v, scrub)),
        Value::Null => false,
        other => scrub.has_short(&other.to_string()),
    }
}

/// Every short secret in `v` masked in place: in strings and keys `***`, a number or boolean
/// holding one becomes the string `***`.
fn mask_short(v: &mut Value, scrub: &Scrub) {
    match v {
        Value::String(s) => *s = scrub.mask_short(s),
        Value::Array(items) => items.iter_mut().for_each(|i| mask_short(i, scrub)),
        Value::Object(map) => {
            let taken = std::mem::take(map);
            for (k, mut item) in taken {
                mask_short(&mut item, scrub);
                map.insert(scrub.mask_short(&k), item);
            }
        }
        Value::Null => {}
        other => {
            if scrub.has_short(&other.to_string()) {
                *other = Value::String(MASK.to_owned());
            }
        }
    }
}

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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn assistant(blocks: Value) -> String {
        json!({"type": "assistant", "message": {"id": "m1", "content": blocks}}).to_string()
    }

    #[test]
    fn a_short_secret_hides_its_field_whole_and_a_long_one_is_masked() {
        let scrub = Scrub::new(["pw42", "LONG-SECRET-1"]);
        let line = assistant(json!([
            {"type": "text", "text": "the password is pw42, ok"},
            {"type": "text", "text": "token LONG-SECRET-1 here"},
            {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "echo pw42"}},
        ]));
        let v: Value = serde_json::from_str(&scrub_line(&line, &scrub)).unwrap();
        let blocks = &v["message"]["content"];
        assert_eq!(blocks[0]["text"], json!(CONTAINS_SECRET));
        assert_eq!(blocks[1]["text"], json!("token *** here"));
        assert_eq!(blocks[2]["input"], json!(CONTAINS_SECRET));
        assert_eq!(blocks[2]["name"], json!("Bash"), "structure kept");
        // The chat items read the hidden text, never `***` inside it.
        let items = items(&mut ChatState::default(), &v, None, &[]);
        assert!(matches!(&items[0], ChatItem::Text { text, .. } if text == CONTAINS_SECRET));
    }

    #[test]
    fn a_tool_result_and_the_rest_of_the_line() {
        let scrub = Scrub::new(["ab1"]);
        let line = json!({"type": "user", "session_id": "xab1y", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text": "ab1"}]},
            {"type": "tool_result", "tool_use_id": "t2", "content": "clean"},
        ]}})
        .to_string();
        let v: Value = serde_json::from_str(&scrub_line(&line, &scrub)).unwrap();
        assert_eq!(
            v["message"]["content"][0]["content"],
            json!(CONTAINS_SECRET)
        );
        assert_eq!(v["message"]["content"][1]["content"], json!("clean"));
        assert_eq!(
            v["session_id"],
            json!("x***y"),
            "a structural value in place"
        );
        // A marker never gets masked, even when the short secret is in its text.
        let marker = Scrub::new(["ret"]);
        let line = assistant(json!([{"type": "text", "text": "ret"}]));
        assert!(scrub_line(&line, &marker).contains(CONTAINS_SECRET));
        let answer = json!({"type": "result", "result": "the ab1", "subtype": "success"});
        let v: Value = serde_json::from_str(&scrub_line(&answer.to_string(), &scrub)).unwrap();
        assert_eq!(v["result"], json!(CONTAINS_SECRET));
        let cost = Scrub::new(["0.25"]);
        let line = json!({"type": "result", "total_cost_usd": 0.25}).to_string();
        assert_eq!(
            scrub_line(&line, &cost),
            r#"{"total_cost_usd":"***","type":"result"}"#
        );
    }

    #[test]
    fn thinking_a_plain_user_message_and_the_tool_output_copy_are_free_text() {
        let scrub = Scrub::new(["pw42"]);
        let shown = |line: Value| -> Value {
            serde_json::from_str(&scrub_line(&line.to_string(), &scrub)).unwrap()
        };
        let v = shown(json!({"type": "assistant", "message": {"content": [
            {"type": "thinking", "thinking": "so pw42 is it", "signature": "s"},
        ]}}));
        assert_eq!(
            v["message"]["content"][0]["thinking"],
            json!(CONTAINS_SECRET)
        );
        assert_eq!(v["message"]["content"][0]["signature"], json!("s"));
        let v = shown(json!({"type": "user", "message": {"role": "user", "content": "use pw42"}}));
        assert_eq!(v["message"]["content"], json!(CONTAINS_SECRET));
        assert_eq!(v["message"]["role"], json!("user"));
        let v = shown(json!({"type": "user",
            "message": {"content": [{"type": "tool_result", "tool_use_id": "t", "content": "ok"}]},
            "tool_use_result": {"stdout": "echo pw42", "stderr": "", "interrupted": false}}));
        assert_eq!(v["tool_use_result"], json!(CONTAINS_SECRET));
        assert_eq!(v["message"]["content"][0]["content"], json!("ok"));
    }

    #[test]
    fn a_line_without_a_short_secret_is_only_long_masked_and_no_json_is_hidden() {
        let scrub = Scrub::new(["pw42", "LONG-SECRET-1"]);
        assert_eq!(scrub_line("x LONG-SECRET-1 y", &scrub), "x *** y");
        assert_eq!(scrub_line("not json pw42", &scrub), CONTAINS_SECRET);
        let clean = assistant(json!([{"type": "text", "text": "hi"}]));
        assert_eq!(
            scrub_line(&clean, &scrub),
            clean,
            "untouched, key order too"
        );
    }
}
