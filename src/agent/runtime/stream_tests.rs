//! `stream`'s tests, split off for the 400-line cap.

use super::*;

#[test]
fn init_and_result_are_picked_out_of_noise() {
    let mut st = Observed::default();
    for line in [
        r#"{"type":"system","subtype":"init","claude_code_version":"2.1.0","model":"m","session_id":"s","mcp_servers":[{"name":"sy-a","status":"connected"},{"name":"sy-b","status":"failed"}]}"#,
        "not json at all",
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"hi"}]}}"#,
        r#"{"type":"brand_new_event","x":1}"#,
        r#"{"type":"result","subtype":"success","is_error":false,"result":"done","structured_output":{"ok":true},"total_cost_usd":0.0123,"num_turns":3}"#,
    ] {
        let _ = observe(&mut st, line, line);
    }
    let r = report(st, "", &[]);
    assert_eq!(r.cli_version.as_deref(), Some("2.1.0"));
    assert_eq!(r.mcp_failed, vec!["sy-b".to_owned()]);
    assert_eq!(r.subtype.as_deref(), Some("success"));
    assert_eq!(r.structured_output, Some(serde_json::json!({"ok": true})));
    assert_eq!(r.total_cost_usd, Some(0.0123));
    assert_eq!(r.num_turns, Some(3));
    assert_eq!(r.session_id.as_deref(), Some("s"));
    assert!(!r.not_logged_in);
}

#[test]
fn a_missing_result_and_a_login_complaint_mean_not_logged_in() {
    let r = report(
        Observed::default(),
        "Error: Not logged in · Please run /login",
        &[],
    );
    assert!(r.not_logged_in);
    assert_eq!(r.subtype, None);
    let r = report(Observed::default(), "segfault", &[]);
    assert!(!r.not_logged_in);
}

fn turn_lines(n: u32, total: &str) -> Vec<String> {
    include_str!("../../../tests/fixtures/fake_claude/session_turn.jsonl")
        .lines()
        .map(|l| l.replace("@N@", &n.to_string()).replace("@TOTAL@", total))
        .collect()
}

#[test]
fn every_result_is_a_turn_costing_what_the_total_grew_by() {
    let mut st = Observed::default();
    let init = include_str!("../../../tests/fixtures/fake_claude/session_init.jsonl");
    let seen = observe(&mut st, init.trim(), init.trim());
    assert!(
        matches!(&seen.chat[..], [ChatItem::System { model: Some(m), .. }] if m == "claude-fake")
    );
    let mut turns = Vec::new();
    let mut chat = Vec::new();
    for (n, total) in [(1, "0.01"), (2, "0.03")] {
        for line in turn_lines(n, total) {
            let seen = observe(&mut st, &line, &line);
            chat.extend(seen.chat);
            turns.extend(seen.turn);
        }
    }
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0].turn, 1);
    assert!(
        (turns[1].cost_usd.unwrap_or(0.0) - 0.02).abs() < 1e-9,
        "{turns:?}"
    );
    assert_eq!(turns[1].text.as_deref(), Some("Answer 2."));
    assert_eq!(turns[1].session_id.as_deref(), Some("sess-1"));
    let sub: Vec<_> = chat
        .iter()
        .filter(|c| match c {
            ChatItem::ToolUse {
                parent_tool_use_id, ..
            }
            | ChatItem::ToolResult {
                parent_tool_use_id, ..
            }
            | ChatItem::Text {
                parent_tool_use_id, ..
            } => parent_tool_use_id.as_deref() == Some("toolu_1a"),
            _ => false,
        })
        .collect();
    assert_eq!(sub.len(), 3, "{sub:?}");
    assert!(
        chat.iter()
            .any(|c| matches!(c, ChatItem::Turn { turn: 2, .. }))
    );
    assert!(observe(&mut st, STREAM_EVENT, STREAM_EVENT).chat.is_empty());
    assert!(observe(&mut st, "{broken", "{broken").chat.is_empty());
}

const STREAM_EVENT: &str = r#"{"type":"stream_event","event":{}}"#;

/// One line as the runtime observes it: raw and with `secrets` masked.
fn feed(st: &mut Observed, raw: &str, secrets: &[&str]) -> Seen {
    let shown = crate::command::output::mask_text(raw, secrets);
    observe(st, raw, &shown)
}

#[test]
fn exact_values_come_raw_and_text_masked() {
    let secrets = ["hunter2-long"];
    let mut st = Observed::default();
    feed(
        &mut st,
        r#"{"type":"system","subtype":"init","model":"m","session_id":"xhunter2-longy"}"#,
        &secrets,
    );
    let seen = feed(
        &mut st,
        r#"{"type":"result","subtype":"success","result":"the hunter2-long","session_id":"xhunter2-longy","total_cost_usd":0.25,"num_turns":1,"structured_output":{"n":1.50}}"#,
        &secrets,
    );
    let turn = seen.turn.unwrap();
    assert_eq!(
        turn.session_id.as_deref(),
        Some("xhunter2-longy"),
        "--resume needs it whole"
    );
    assert_eq!(turn.text.as_deref(), Some("the ***"));
    assert_eq!(turn.total_cost_usd, Some(0.25));
    assert!(
        seen.chat
            .iter()
            .all(|c| !c.to_line().contains("hunter2-long"))
    );
    let r = report(st, "", &["hunter2-long".to_owned()]);
    assert_eq!(r.session_id.as_deref(), Some("xhunter2-longy"));
    assert_eq!(r.text.as_deref(), Some("the ***"));
    assert_eq!(r.structured_output, Some(serde_json::json!({"n": 1.5})));
}

#[test]
fn a_compared_subtype_comes_raw_and_a_switchyard_server_keeps_its_prefix() {
    // A long secret inside the CLI's constants: the chat shows them masked.
    let secrets = ["error_max_turns", "sy-endpoint-b"];
    let mut st = Observed::default();
    let seen = feed(
        &mut st,
        r#"{"type":"system","subtype":"init","model":"m","mcp_servers":[{"name":"sy-endpoint-b","status":"failed"},{"name":"plain","status":"failed"}]}"#,
        &secrets,
    );
    assert!(
        matches!(&seen.chat[..], [ChatItem::System { mcp_failed, .. }] if mcp_failed == &["***", "plain"]),
        "{:?}",
        seen.chat
    );
    let seen = feed(
        &mut st,
        r#"{"type":"result","subtype":"error_max_turns","is_error":true,"result":"ok"}"#,
        &secrets,
    );
    assert_eq!(seen.turn.unwrap().subtype.as_deref(), Some("***"));
    let r = report(st, "", &[]);
    assert_eq!(
        r.subtype.as_deref(),
        Some("error_max_turns"),
        "a constant it compares"
    );
    assert_eq!(r.mcp_failed, vec!["sy-***".to_owned(), "plain".into()]);
}

/// A result line whose `structured_output` is `so`.
fn result_with(so: &str) -> String {
    format!(r#"{{"type":"result","subtype":"success","result":"ok","structured_output":{so}}}"#)
}

#[test]
fn structured_output_is_masked_as_json_and_numbers_never() {
    // #72: a number (or a value under eight bytes) is no secret masking finds.
    let mut st = Observed::default();
    let raw = result_with(r#"{"t": "pw hunter2-long", "n": 1.50, "port": 443}"#);
    let secrets = ["hunter2-long".to_owned(), "1.50".into(), "443".into()];
    let shown = crate::command::output::mask_text(&raw, &secrets);
    let _ = observe(&mut st, &raw, &shown);
    let r = report(st, "", &secrets);
    assert_eq!(
        r.structured_output,
        Some(serde_json::json!({"t": "pw ***", "n": 1.5, "port": 443}))
    );
    // A secret outside its strings leaves it out — found in the raw digits, also where the
    // parsed number no longer holds them (`1.0123456700` parses as `1.01234567`).
    for (so, secret) in [
        (r#"{"x": 901234567}"#, "01234567"),
        (r#"{"x": 1.0123456700}"#, "0123456700"),
        (r#"{"x": 1.0123456700e3}"#, "0123456700e3"),
        // A big integer parses as an `f64`.
        (
            r#"{"n": 9012345678901234567890123}"#,
            "012345678901234567890",
        ),
    ] {
        let mut st = Observed::default();
        let raw = result_with(so);
        let _ = observe(&mut st, &raw, &raw);
        let r = report(st, "", &[secret.to_owned()]);
        assert_eq!(r.structured_output, None, "{so}");
        assert_eq!(r.subtype.as_deref(), Some("success"));
    }
    let mut st = Observed::default();
    let _ = observe(&mut st, &result_with("null"), &result_with("null"));
    assert_eq!(report(st, "", &[]).structured_output, None);
}

#[test]
fn a_result_whose_masked_line_broke_still_reports_a_subtype() {
    // A long secret inside a number: the masked line is no JSON, the result still came.
    let secrets = ["01234567"];
    let mut st = Observed::default();
    let seen = feed(
        &mut st,
        r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"x","total_cost_usd":0.901234567}"#,
        &secrets,
    );
    let turn = seen.turn.unwrap();
    assert_eq!(turn.subtype.as_deref(), Some("***"));
    assert_eq!(turn.text.as_deref(), Some("***"));
    assert!(
        matches!(&seen.chat[..], [ChatItem::Turn { subtype: Some(t), .. }] if t == "***"),
        "the chat agrees with the report: {:?}",
        seen.chat
    );
    let r = report(st, "", &["01234567".to_owned()]);
    assert_eq!(r.subtype.as_deref(), Some("***"));
    assert_eq!(r.text.as_deref(), Some("***"));
    assert!(r.is_error);
}
