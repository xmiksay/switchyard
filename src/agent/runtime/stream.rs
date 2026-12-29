//! Claude Code's `--output-format stream-json` as the runner observes it (roadmap Fáze 7, 8): the
//! last `system/init` (CLI version, model, MCP servers' status), every `result` event — a turn's
//! end, whose cost is the growth of the process's cumulative `total_cost_usd` — and each line's
//! chat items (`stream_chat`). Tolerant by design — an unknown event, a missing field or a broken
//! line is ignored, so a CLI release that adds events does not break a run (roadmap risk 5).
//!
//! Each line comes twice: raw and scrubbed of the run's secrets (`stream_scrub::scrub_line`).
//! What the CLI generates and switchyard needs exact — event types, the session id
//! (`--resume`), the cost, the turn count, `is_error`, the result's `subtype` and the MCP
//! servers' status and names (compared exactly by `runtime::agent_result`, which masks them where
//! it stores or quotes them) and `structured_output` (masked as JSON by the runner and the
//! server, `command::output::mask_json`) — is read from the raw line; everything shown as text
//! (the chat, a turn's or the result's text, a turn's subtype, CLI version, model) from the
//! scrubbed one, so a secret never leaves the runner through them.

use serde_json::Value;

use super::stream_chat::{self, ChatState};
use crate::agent::chat::{self, ChatItem};
use crate::command::output::CONTAINS_SECRET;
use crate::runner::protocol::{AgentReport, TurnReport};

/// What has been seen so far.
#[derive(Debug, Default, Clone)]
pub struct Observed {
    pub cli_version: Option<String>,
    pub model: Option<String>,
    pub session_id: Option<String>,
    /// MCP servers not connected, raw names (the report's, compared exactly).
    pub mcp_failed: Vec<String>,
    /// The same servers' names scrubbed (the chat's).
    pub mcp_failed_shown: Vec<String>,
    /// The last `result` event, raw (its numbers, subtype, session id and `structured_output`).
    pub result: Option<Value>,
    /// The same event scrubbed (its text).
    pub shown_result: Option<Value>,
    pub not_logged_in: bool,
    /// `result` events seen (turns of this process).
    pub turns: u32,
    /// The last `total_cost_usd` (cumulative over the process).
    pub last_total: f64,
    pub chat: ChatState,
}

/// What one line showed.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Seen {
    /// A turn ended (a `result` event).
    pub turn: Option<TurnReport>,
    pub chat: Vec<ChatItem>,
}

/// Phrases the CLI prints when it has no usable login (Rozhodnutí 7/Q2: the operator's job).
const NOT_LOGGED_IN: &[&str] = &[
    "not logged in",
    "please run /login",
    "invalid api key",
    "authentication_error",
    "oauth token has expired",
];

pub fn mentions_login(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    NOT_LOGGED_IN.iter().any(|p| lower.contains(p))
}

/// One line of stdout, `raw` and `shown` (the same line scrubbed of the run's secrets).
pub fn observe(state: &mut Observed, raw: &str, shown: &str) -> Seen {
    let Ok(v) = serde_json::from_str::<Value>(raw.trim()) else {
        if mentions_login(raw) {
            state.not_logged_in = true;
        }
        return Seen::default();
    };
    let shown = serde_json::from_str::<Value>(shown.trim()).unwrap_or(Value::Null);
    let mut turn = None;
    let s = |k: &str| shown.get(k).and_then(Value::as_str).map(str::to_owned);
    match (
        v.get("type").and_then(Value::as_str),
        v.get("subtype").and_then(Value::as_str),
    ) {
        (Some("system"), Some("init")) => {
            state.cli_version = s("claude_code_version").or(state.cli_version.take());
            state.model = s("model").or(state.model.take());
            state.session_id = stream_chat::s(&v, "session_id").or(state.session_id.take());
            let servers = v.get("mcp_servers").and_then(Value::as_array);
            let failed: Vec<(usize, String)> = servers
                .into_iter()
                .flatten()
                .enumerate()
                .filter(|(_, m)| m.get("status").and_then(Value::as_str) != Some("connected"))
                .filter_map(|(i, m)| Some((i, m.get("name")?.as_str()?.to_owned())))
                .collect();
            // A name scrubbing changed (a secret in it, or a short one in a key on its path) is
            // hidden whole.
            state.mcp_failed_shown = failed
                .iter()
                .map(|(i, name)| {
                    let at = format!("/mcp_servers/{i}/name");
                    stream_chat::whole(Some(name), shown.pointer(&at).and_then(Value::as_str))
                        .unwrap_or_else(|| CONTAINS_SECRET.to_owned())
                })
                .collect();
            state.mcp_failed = failed.into_iter().map(|(_, n)| n).collect();
        }
        (Some("result"), _) => {
            if v.get("is_error").and_then(Value::as_bool) == Some(true)
                && stream_chat::s(&v, "result").is_some_and(|r| mentions_login(&r))
            {
                state.not_logged_in = true;
            }
            turn = Some(turn_report(state, &v, &shown));
            state.result = Some(v.clone());
            state.shown_result = Some(shown.clone());
        }
        _ => {}
    }
    let chat = stream_chat::items(
        &mut state.chat,
        &v,
        &shown,
        turn.as_ref().map(|t: &TurnReport| (t.turn, t.cost_usd)),
        &state.mcp_failed_shown,
    );
    Seen { turn, chat }
}

/// A `result` event as a turn: the cost is what the cumulative total grew by (a total below the
/// last one — a CLI that reports per turn — counts whole).
fn turn_report(state: &mut Observed, v: &Value, shown: &Value) -> TurnReport {
    state.turns += 1;
    let total = v.get("total_cost_usd").and_then(Value::as_f64);
    let cost_usd = total.map(|t| {
        let delta = if t >= state.last_total {
            t - state.last_total
        } else {
            t
        };
        state.last_total = t;
        delta
    });
    if let Some(id) = stream_chat::s(v, "session_id") {
        state.session_id = Some(id);
    }
    TurnReport {
        turn: state.turns,
        subtype: stream_chat::whole(
            v.get("subtype").and_then(Value::as_str),
            shown.get("subtype").and_then(Value::as_str),
        )
        .map(|t| chat::cut(&t, 64)),
        is_error: v.get("is_error").and_then(Value::as_bool).unwrap_or(false),
        text: stream_chat::s(shown, "result").map(|t| chat::cut(&t, 4096)),
        cost_usd,
        total_cost_usd: total,
        session_id: state.session_id.clone(),
        num_turns: v
            .get("num_turns")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
    }
}

pub fn report(state: Observed, stderr: &str) -> AgentReport {
    let r = state.result.unwrap_or(Value::Null);
    let shown = state.shown_result.unwrap_or(Value::Null);
    let not_logged_in = state.not_logged_in || (r.is_null() && mentions_login(stderr));
    AgentReport {
        cli_version: state.cli_version,
        model: state.model,
        subtype: stream_chat::s(&r, "subtype"),
        is_error: r.get("is_error").and_then(Value::as_bool).unwrap_or(false),
        text: stream_chat::s(&shown, "result"),
        structured_output: r.get("structured_output").filter(|v| !v.is_null()).cloned(),
        total_cost_usd: r.get("total_cost_usd").and_then(Value::as_f64),
        num_turns: r
            .get("num_turns")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
        session_id: stream_chat::s(&r, "session_id").or(state.session_id),
        mcp_failed: state.mcp_failed,
        not_logged_in,
        idle_closed: false,
    }
}

#[cfg(test)]
mod tests {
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
        let r = report(st, "");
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
        );
        assert!(r.not_logged_in);
        assert_eq!(r.subtype, None);
        let r = report(Observed::default(), "segfault");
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
        let r = report(st, "");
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
        let r = report(st, "");
        assert_eq!(r.subtype.as_deref(), Some("success"));
        assert_eq!(r.mcp_failed, vec!["sy-b".to_owned()]);
    }
}
