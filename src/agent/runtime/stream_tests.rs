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

#[test]
fn exact_values_come_raw_and_text_only_scrubbed() {
    use crate::command::output::{CONTAINS_SECRET, Scrub};
    let scrub = Scrub::new(["ab1"]);
    let mut st = Observed::default();
    let mut feed = |raw: &str| {
        let shown = super::super::stream_scrub::scrub_line(raw, &scrub);
        observe(&mut st, raw, &shown)
    };
    feed(r#"{"type":"system","subtype":"init","model":"m","session_id":"xab1y"}"#);
    let seen = feed(
        r#"{"type":"result","subtype":"success","result":"the ab1","session_id":"xab1y","total_cost_usd":0.25,"num_turns":1,"structured_output":{"n":1.5}}"#,
    );
    let turn = seen.turn.unwrap();
    assert_eq!(
        turn.session_id.as_deref(),
        Some("xab1y"),
        "--resume needs it whole"
    );
    assert_eq!(turn.text.as_deref(), Some(CONTAINS_SECRET));
    assert_eq!(turn.total_cost_usd, Some(0.25));
    assert!(seen.chat.iter().all(|c| !c.to_line().contains("ab1")));
    let r = report(st, "", &[]);
    assert_eq!(r.session_id.as_deref(), Some("xab1y"));
    assert_eq!(r.text.as_deref(), Some(CONTAINS_SECRET));
    assert_eq!(r.structured_output, Some(serde_json::json!({"n": 1.5})));
}

#[test]
fn the_subtype_and_mcp_status_come_raw_and_the_chat_hides_them_whole() {
    use crate::command::output::{CONTAINS_SECRET, Scrub};
    // `ess` garbles `success`, `nec` `connected` and `sy-` every switchyard server's name.
    let scrub = Scrub::new(["ess", "nec", "sy-"]);
    let mut st = Observed::default();
    let mut feed = |raw: &str| {
        let shown = super::super::stream_scrub::scrub_line(raw, &scrub);
        observe(&mut st, raw, &shown)
    };
    let seen = feed(
        r#"{"type":"system","subtype":"init","model":"m","mcp_servers":[{"name":"sy-a","status":"connected"},{"name":"sy-b","status":"failed"}]}"#,
    );
    assert!(
        matches!(&seen.chat[..], [ChatItem::System { mcp_failed, .. }] if mcp_failed == &[CONTAINS_SECRET]),
        "{:?}",
        seen.chat
    );
    let seen = feed(r#"{"type":"result","subtype":"success","is_error":false,"result":"ok"}"#);
    assert!(
        matches!(&seen.chat[..], [ChatItem::Turn { subtype: Some(t), .. }] if t == CONTAINS_SECRET)
    );
    assert_eq!(seen.turn.unwrap().subtype.as_deref(), Some(CONTAINS_SECRET));
    let r = report(st, "", &[]);
    assert_eq!(
        r.subtype.as_deref(),
        Some("success"),
        "a constant it compares"
    );
    assert_eq!(
        r.mcp_failed,
        vec![format!("sy-{CONTAINS_SECRET}")],
        "the name hidden, its constant prefix kept"
    );
}

#[test]
fn a_subtype_or_server_name_holding_a_secret_is_reported_hidden() {
    use crate::command::output::{CONTAINS_SECRET, Scrub};
    let secrets = ["LONG-SECRET-1".to_owned(), "ab1".to_owned()];
    let scrub = Scrub::new(&secrets);
    let mut st = Observed::default();
    let mut feed = |raw: &str| {
        let shown = super::super::stream_scrub::scrub_line(raw, &scrub);
        observe(&mut st, raw, &shown)
    };
    feed(
        r#"{"type":"system","subtype":"init","mcp_servers":[{"name":"other-ab1","status":"failed"},{"name":"plain","status":"failed"}]}"#,
    );
    feed(r#"{"type":"result","subtype":"error_LONG-SECRET-1","is_error":true}"#);
    let r = report(st, "", &secrets);
    assert_eq!(r.subtype.as_deref(), Some(CONTAINS_SECRET));
    assert_eq!(
        r.mcp_failed,
        vec![CONTAINS_SECRET.to_owned(), "plain".into()]
    );
}

/// A result line whose `structured_output` is `so`.
fn result_with(so: &str) -> String {
    format!(r#"{{"type":"result","subtype":"success","result":"ok","structured_output":{so}}}"#)
}

#[test]
fn structured_output_is_masked_from_its_raw_text_or_withheld() {
    use crate::command::output::Scrub;
    for (so, secret) in [
        (r#"{"x": 912345678}"#, "12345678"),
        (
            r#"{"n": 12345678901234567890123}"#,
            "12345678901234567890123",
        ),
        (r#"{"x": 1.50}"#, "1.50"),
    ] {
        let secrets = [secret.to_owned()];
        let scrub = Scrub::new(&secrets);
        let mut st = Observed::default();
        let raw = result_with(so);
        let shown = super::super::stream_scrub::scrub_line(&raw, &scrub);
        let _ = observe(&mut st, &raw, &shown);
        let r = report(st, "", &secrets);
        assert_eq!(r.structured_output, None, "{so}");
        assert_eq!(r.subtype.as_deref(), Some("success"));
    }
    let mut st = Observed::default();
    let raw = result_with(r#"{"t": "pw hunter2-long", "n": 1.50}"#);
    let _ = observe(&mut st, &raw, &raw);
    let r = report(st, "", &["hunter2-long".to_owned()]);
    assert_eq!(
        r.structured_output,
        Some(serde_json::json!({"t": "pw ***", "n": 1.5}))
    );
    let mut st = Observed::default();
    let _ = observe(&mut st, &result_with("null"), &result_with("null"));
    assert_eq!(report(st, "", &[]).structured_output, None);
}
