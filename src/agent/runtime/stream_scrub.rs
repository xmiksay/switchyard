//! A stream-json line without the run's secrets (#59), before it is stored, shown or mapped to
//! chat items (`stream_chat`): the transcript hides a field holding a short secret whole, as the
//! run's inputs do. The observer reads exact values (session id, cost, subtype) from the raw
//! line (`stream`).

use serde_json::Value;

use crate::command::output::{CONTAINS_SECRET, MASK, Scrub};

/// One stream-json line without the run's secrets, before it is stored or shown: every long
/// secret masked where it occurs; a short one (`command::output::SHORT_SECRET_BYTES`) hides
/// whole the free-text field it is in ([`free_text`]: text, thinking, tool input and output, the
/// answer), never `***` inside text whose rest the reader may know. Anywhere else (a structural
/// value or key, `structured_output`) a short secret is masked in place, so the line keeps its
/// shape (the observer reads exact values from the raw line instead); a line that is no JSON is
/// hidden whole.
pub fn scrub_line(line: &str, scrub: &Scrub) -> String {
    let masked = scrub.mask_long(line);
    if !scrub.has_short(&masked) {
        return masked;
    }
    // Parsed as they are, `1.50` would come back `1.5` and keep a secret from being found: the
    // free-text check reads numbers and literals a short secret touches as strings of their own
    // text, the line shown has them `***` whole (the same shape, so the same pointers).
    let (Ok(quoted), Ok(mut v)) = (
        serde_json::from_str::<Value>(&scrub.quote_short(&masked)),
        serde_json::from_str::<Value>(&scrub.mask_short_scalars(&masked)),
    ) else {
        return CONTAINS_SECRET.to_owned();
    };
    // The free-text fields first, while their keys are still whole: masking a key on a path
    // first would lose the field. The marker survives the masking after (`output::finish`).
    for p in free_text(&quoted) {
        if quoted.pointer(&p).is_some_and(|f| holds_short(f, scrub))
            && let Some(f) = v.pointer_mut(&p)
        {
            *f = Value::String(CONTAINS_SECRET.to_owned());
        }
    }
    mask_short(&mut v, scrub);
    v.to_string()
}

/// The JSON pointers of a line's free-text fields: each content block's text, thinking, tool
/// input (any block's `input`: `tool_use`, `server_tool_use`, `mcp_tool_use`, …) or tool result
/// (the `content` of any `*_result` block), a message whose `content` is one string, the CLI's
/// top-level copy of a tool's output (`tool_use_result`), a `result` event's answer, each of its
/// `errors` and the tool input of each of its `permission_denials`.
fn free_text(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if v.get("type").and_then(Value::as_str) == Some("result") {
        out.push("/result".to_owned());
        let errors = v
            .get("errors")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        out.extend((0..errors).map(|i| format!("/errors/{i}")));
        let denials = v.get("permission_denials").and_then(Value::as_array);
        for (i, d) in denials.into_iter().flatten().enumerate() {
            if d.get("tool_input").is_some() {
                out.push(format!("/permission_denials/{i}/tool_input"));
            }
        }
    }
    if v.get("tool_use_result").is_some() {
        out.push("/tool_use_result".to_owned());
    }
    if v.pointer("/message/content").is_some_and(Value::is_string) {
        out.push("/message/content".to_owned());
    }
    for (i, b) in content_blocks(v).into_iter().flatten().enumerate() {
        let kind = b.get("type").and_then(Value::as_str).unwrap_or("");
        let fields: &[&str] = match kind {
            "text" => &["text"],
            "thinking" => &["thinking"],
            k if k.ends_with("_result") => &["content"],
            _ => &[],
        };
        for f in fields
            .iter()
            .copied()
            .chain(b.get("input").map(|_| "input"))
        {
            out.push(format!("/message/content/{i}/{f}"));
        }
    }
    out
}

pub(super) fn content_blocks(v: &Value) -> Option<&Vec<Value>> {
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
    }

    #[test]
    fn a_short_secret_in_a_key_on_the_path_still_hides_the_field_whole() {
        // `ess` is in `message`: the field is found before the key is masked.
        let scrub = Scrub::new(["ess", "ont"]);
        let line = assistant(json!([{"type": "text", "text": "a fine success"}]));
        let shown = scrub_line(&line, &scrub);
        assert!(!shown.contains("fine"), "{shown}");
        let v: Value = serde_json::from_str(&shown).unwrap();
        assert_eq!(v["m***age"]["c***ent"][0]["text"], json!(CONTAINS_SECRET));
    }

    #[test]
    fn every_tool_input_and_permission_denial_is_free_text() {
        let scrub = Scrub::new(["pw42"]);
        let shown = |line: Value| -> Value {
            serde_json::from_str(&scrub_line(&line.to_string(), &scrub)).unwrap()
        };
        let v = shown(json!({"type": "assistant", "message": {"content": [
            {"type": "server_tool_use", "id": "s1", "name": "web_search", "input": {"q": "pw42 x"}},
            {"type": "mcp_tool_use", "id": "m1", "name": "f", "server_name": "sy", "input": {"a": "pw42"}},
            {"type": "web_search_tool_result", "tool_use_id": "s1", "content": [{"url": "u/pw42"}]},
        ]}}));
        let blocks = &v["message"]["content"];
        for i in 0..2 {
            assert_eq!(blocks[i]["input"], json!(CONTAINS_SECRET), "{i}");
        }
        assert_eq!(blocks[2]["content"], json!(CONTAINS_SECRET));
        assert_eq!(blocks[0]["name"], json!("web_search"));
        let v = shown(
            json!({"type": "result", "subtype": "success", "result": "ok",
            "permission_denials": [
                {"tool_name": "Bash", "tool_use_id": "t", "tool_input": {"command": "cat pw42 && ls"}},
                {"tool_name": "Write", "tool_use_id": "u", "tool_input": {"file_path": "x"}},
            ]}),
        );
        assert_eq!(
            v["permission_denials"][0]["tool_input"],
            json!(CONTAINS_SECRET)
        );
        assert_eq!(v["permission_denials"][0]["tool_name"], json!("Bash"));
        assert_eq!(
            v["permission_denials"][1]["tool_input"],
            json!({"file_path": "x"})
        );
        assert_eq!(v["result"], json!("ok"));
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
        // A number whose text holds a short secret that its parsed value would not.
        let cost = Scrub::new(["0.10", "1E2"]);
        let line = json!({"type": "result"}).to_string();
        let line = line.replace(
            '}',
            r#","total_cost_usd":0.10,"n":1E2,"tool_use_result":[0.100]}"#,
        );
        let v: Value = serde_json::from_str(&scrub_line(&line, &cost)).unwrap();
        assert_eq!(v["total_cost_usd"], json!(MASK));
        assert_eq!(v["n"], json!(MASK));
        assert_eq!(v["tool_use_result"], json!(CONTAINS_SECRET));
        // A secret inside a number (reported raw elsewhere) masks the number whole.
        let pin = Scrub::new(["2345", "als"]);
        let line = r#"{"type":"result","total_cost_usd":0.123456,"is_error":false}"#;
        let v: Value = serde_json::from_str(&scrub_line(line, &pin)).unwrap();
        assert_eq!(v["total_cost_usd"], json!(MASK));
        assert_eq!(v["is_error"], json!(MASK));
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
    fn a_result_events_errors_are_free_text() {
        let scrub = Scrub::new(["pw42"]);
        let line = json!({"type": "result", "subtype": "error_during_execution",
            "errors": ["failed with pw42 set", "other"]});
        let v: Value = serde_json::from_str(&scrub_line(&line.to_string(), &scrub)).unwrap();
        assert_eq!(v["errors"], json!([CONTAINS_SECRET, "other"]));
    }

    #[test]
    fn a_secret_json_escapes_is_found_in_the_line() {
        // A PEM-like key (newlines) and a short secret with a quote: the line holds both only
        // escaped.
        let pem = "-----BEGIN KEY-----\nMIIBOgIBAAJB\n-----END KEY-----";
        let scrub = Scrub::new([pem, "a\"b"]);
        let line = assistant(json!([
            {"type": "text", "text": format!("the key: {pem}")},
            {"type": "text", "text": "say a\"b now"},
        ]));
        assert!(line.contains("\\n") && line.contains("a\\\"b"), "{line}");
        let shown = scrub_line(&line, &scrub);
        assert!(
            !shown.contains("MIIBOgIBAAJB") && !shown.contains("a\\\"b"),
            "{shown}"
        );
        let v: Value = serde_json::from_str(&shown).unwrap();
        assert_eq!(v["message"]["content"][0]["text"], json!("the key: ***"));
        assert_eq!(v["message"]["content"][1]["text"], json!(CONTAINS_SECRET));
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
