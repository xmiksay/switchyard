//! Claude Code's `--output-format stream-json` as the runner observes it (roadmap Fáze 7, 8): the
//! last `system/init` (CLI version, model, MCP servers' status), every `result` event — a turn's
//! end, whose cost is the growth of the process's cumulative `total_cost_usd` — and each line's
//! chat items (`stream_chat`). Tolerant by design — an unknown event, a missing field or a broken
//! line is ignored, so a CLI release that adds events does not break a run (roadmap risk 5).
//!
//! Each line comes twice: raw and with the run's secrets masked (`command::output::mask_text`).
//! What the CLI generates and switchyard needs exact — event types, the session id
//! (`--resume`), the cost, the turn count, `is_error` and the MCP servers' status — is read from
//! the raw line; everything shown as text (the chat, a turn's or the result's text, CLI version,
//! model) from the masked one, so a secret never leaves the runner through them. The report's
//! `subtype` and failed MCP servers' names, which `runtime::agent_result` compares, are the
//! masked ones too, but for the constants it compares (`runner::protocol::COMPARED_SUBTYPES`,
//! `SY_SERVER_PREFIX`): a subtype it compares is sent as it is, a switchyard server's name keeps
//! its prefix. `structured_output` is masked from its raw text (`command::output::masked_json`) —
//! left out when a secret lies outside its strings, a number's digits included.

use serde_json::Value;

use super::stream_chat::{self, ChatState};
use crate::agent::chat::{self, ChatItem};
use crate::command::output::{self, MASK};
use crate::runner::protocol::{AgentReport, COMPARED_SUBTYPES, SY_SERVER_PREFIX, TurnReport};

/// What has been seen so far.
#[derive(Debug, Default, Clone)]
pub struct Observed {
    pub cli_version: Option<String>,
    pub model: Option<String>,
    pub session_id: Option<String>,
    /// MCP servers not connected, as the report names them ([`reported_name`]).
    pub mcp_failed: Vec<String>,
    /// The same servers' names masked (the chat's).
    pub mcp_failed_shown: Vec<String>,
    /// The last `result` event, raw (its numbers, subtype, session id and `structured_output`).
    pub result: Option<Value>,
    /// The same event masked (its text).
    pub shown_result: Option<Value>,
    /// Its `structured_output` as the CLI wrote it (`None` for none or `null`).
    pub structured_raw: Option<String>,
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

/// One line of stdout, `raw` and `shown` (the same line with the run's secrets masked).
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
            // As masked; `***` when masking broke the line (a secret across its structure).
            state.mcp_failed_shown = failed
                .iter()
                .map(|(i, _)| {
                    let at = format!("/mcp_servers/{i}/name");
                    let name = shown.pointer(&at).and_then(Value::as_str);
                    name.unwrap_or(MASK).to_owned()
                })
                .collect();
            state.mcp_failed = failed
                .iter()
                .zip(&state.mcp_failed_shown)
                .map(|((_, raw), shown)| reported_name(raw, shown))
                .collect();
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
            state.structured_raw = raw_structured(raw);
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
        subtype: stream_chat::s(v, "subtype").map(|_| {
            // `***` when masking broke the line (a secret inside a number).
            let shown = stream_chat::s(shown, "subtype").unwrap_or_else(|| MASK.to_owned());
            chat::cut(&shown, 64)
        }),
        is_error: v.get("is_error").and_then(Value::as_bool).unwrap_or(false),
        text: shown_text(v, shown).map(|t| chat::cut(&t, 4096)),
        cost_usd,
        total_cost_usd: total,
        session_id: state.session_id.clone(),
        num_turns: v
            .get("num_turns")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
    }
}

/// A `result` event's text as shown: masked, `***` when masking broke the line.
fn shown_text(raw: &Value, shown: &Value) -> Option<String> {
    stream_chat::s(raw, "result")
        .map(|_| stream_chat::s(shown, "result").unwrap_or_else(|| MASK.to_owned()))
}

/// A `result` subtype as reported: one `runtime::agent_result` compares as it is, any other as
/// the chat shows it — `***` when masking broke the line (a secret inside a number), so a result
/// that came is never reported as none.
fn reported_subtype(raw: Option<&str>, shown: Option<&str>) -> Option<String> {
    match raw {
        Some(t) if COMPARED_SUBTYPES.contains(&t) => Some(t.to_owned()),
        Some(_) => Some(shown.unwrap_or(MASK).to_owned()),
        None => None,
    }
}

/// A failed MCP server's name as reported: as the chat shows it, but a switchyard server's
/// (compared by its [`SY_SERVER_PREFIX`]) keeps that constant prefix when masking changed it.
fn reported_name(raw: &str, shown: &str) -> String {
    if shown != raw && raw.starts_with(SY_SERVER_PREFIX) {
        format!("{SY_SERVER_PREFIX}{MASK}")
    } else {
        shown.to_owned()
    }
}

/// The raw text of a `result` event's `structured_output`: parsed, `1.0123456700` is
/// `1.01234567` and a long integer an `f64`, and a secret in their digits could no longer be found.
fn raw_structured(line: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Result<'a> {
        #[serde(borrow, default)]
        structured_output: Option<&'a serde_json::value::RawValue>,
    }
    let r: Result = serde_json::from_str(line.trim()).ok()?;
    r.structured_output.map(|v| v.get().to_owned())
}

/// The report once the process ended; `secrets` mask `structured_output`.
pub fn report(state: Observed, stderr: &str, secrets: &[String]) -> AgentReport {
    let r = state.result.unwrap_or(Value::Null);
    let shown = state.shown_result.unwrap_or(Value::Null);
    let not_logged_in = state.not_logged_in || (r.is_null() && mentions_login(stderr));
    AgentReport {
        cli_version: state.cli_version,
        model: state.model,
        subtype: reported_subtype(
            r.get("subtype").and_then(Value::as_str),
            shown.get("subtype").and_then(Value::as_str),
        ),
        is_error: r.get("is_error").and_then(Value::as_bool).unwrap_or(false),
        text: shown_text(&r, &shown),
        structured_output: state
            .structured_raw
            .and_then(|raw| output::masked_json(raw.as_bytes(), secrets)),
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
#[path = "stream_tests.rs"]
mod tests;
