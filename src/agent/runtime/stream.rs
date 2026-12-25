//! Claude Code's `--output-format stream-json` as the runner observes it (roadmap Fáze 7): the
//! last `system/init` (CLI version, model, MCP servers' status) and the last `result` event.
//! Tolerant by design — an unknown event, a missing field or a broken line is ignored, so a CLI
//! release that adds events does not break a run (roadmap risk 5).

use serde_json::Value;

use crate::runner::protocol::AgentReport;

/// What has been seen so far.
#[derive(Debug, Default, Clone)]
pub struct Observed {
    pub cli_version: Option<String>,
    pub model: Option<String>,
    pub session_id: Option<String>,
    pub mcp_failed: Vec<String>,
    pub result: Option<Value>,
    pub not_logged_in: bool,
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

pub fn observe(state: &mut Observed, line: &str) {
    let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
        if mentions_login(line) {
            state.not_logged_in = true;
        }
        return;
    };
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    match (
        v.get("type").and_then(Value::as_str),
        v.get("subtype").and_then(Value::as_str),
    ) {
        (Some("system"), Some("init")) => {
            state.cli_version = s("claude_code_version").or(state.cli_version.take());
            state.model = s("model").or(state.model.take());
            state.session_id = s("session_id").or(state.session_id.take());
            state.mcp_failed = v
                .get("mcp_servers")
                .and_then(Value::as_array)
                .map(|servers| {
                    servers
                        .iter()
                        .filter(|m| m.get("status").and_then(Value::as_str) != Some("connected"))
                        .filter_map(|m| m.get("name").and_then(Value::as_str).map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
        }
        (Some("result"), _) => {
            if v.get("is_error").and_then(Value::as_bool) == Some(true)
                && s("result").is_some_and(|r| mentions_login(&r))
            {
                state.not_logged_in = true;
            }
            state.result = Some(v);
        }
        _ => {}
    }
}

pub fn report(state: Observed, stderr: &str) -> AgentReport {
    let r = state.result.unwrap_or(Value::Null);
    let s = |k: &str| r.get(k).and_then(Value::as_str).map(str::to_owned);
    let not_logged_in = state.not_logged_in || (r.is_null() && mentions_login(stderr));
    AgentReport {
        cli_version: state.cli_version,
        model: state.model,
        subtype: s("subtype"),
        is_error: r.get("is_error").and_then(Value::as_bool).unwrap_or(false),
        text: s("result"),
        structured_output: r.get("structured_output").filter(|v| !v.is_null()).cloned(),
        total_cost_usd: r.get("total_cost_usd").and_then(Value::as_f64),
        num_turns: r
            .get("num_turns")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
        session_id: s("session_id").or(state.session_id),
        mcp_failed: state.mcp_failed,
        not_logged_in,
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
            observe(&mut st, line);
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
}
