//! `agent_send(session_id, text)` from a script (roadmap Fáze 8, Rozhodnutí 8/Q3, 8/Q4) and what
//! `agent_status()` adds for a session.
//!
//! **Definer rights, narrowly:** only the script whose `agent()` started the session sends into
//! it — the session's `started_by_script`, an agent of its `agents` manifest, in its scope. Any
//! other id is `Err(not_found)`, like one that does not exist. A draft run sends nothing
//! (`draft_call_denied`). The text is wrapped as data (`<input>…</input>`), the call costs one of
//! the run's calls and is a write (a hook is not retried after it). An ended session continues
//! (a new run under the start-time limits of the script's caller); refusals are
//! `Err(#{kind})`: `message_too_large`, `session_busy`, `session_not_resumable`,
//! `session_definition_changed`, `agent_busy`, `daily_budget_exceeded`, `budget_exceeded`,
//! `write_not_marked`, `unsupported`.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::model::agent_session::MAX_MESSAGE_BYTES;
use crate::model::{MessageAuthor, Slug};
use crate::resolve::EndpointPlan;
use crate::store::{RunChannel, RunVisibility};

use super::agent_session_send::{SendAs, SendError, send as send_message, session_status};
use super::body::WRITE_NOT_MARKED;
use super::budget::BudgetMeter;
use super::error_object::refusal;
use super::run::RunLink;

fn manifest_has(plan: &EndpointPlan, script: &Slug, agent: &str) -> bool {
    plan.script_agents
        .get(script)
        .is_some_and(|m| m.iter().any(|a| a.as_str() == agent))
}

pub(crate) async fn send(
    link: &RunLink<'_>,
    plan: &EndpointPlan,
    meter: &BudgetMeter,
    script: &Slug,
    session_id: &str,
    text: &str,
) -> Result<Value, Value> {
    let Some((exec, spec, _)) = link.run else {
        return Err(refusal(
            "unsupported",
            "agent_send() is only available inside a run",
        ));
    };
    let not_found = || {
        refusal(
            "not_found",
            &format!("no session {session_id:?} started by this script"),
        )
    };
    let id: uuid::Uuid = session_id.parse().map_err(|_| not_found())?;
    let session = exec
        .stores()
        .agent_session()
        .get(id)
        .await
        .map_err(|e| refusal("internal", &e.to_string()))?
        .ok_or_else(not_found)?;
    if session.scope != plan.scope
        || session.started_by_script.as_deref() != Some(script.as_str())
        || !manifest_has(plan, script, &session.agent_slug)
    {
        return Err(not_found());
    }
    if plan.draft.is_some() {
        return Err(refusal(
            "draft_call_denied",
            "agent_send() does not write into a session from a draft run",
        ));
    }
    let text = crate::agent::prompt::as_input(text);
    if text.len() > MAX_MESSAGE_BYTES {
        return Err(refusal(
            "message_too_large",
            "agent_send(): a message holds at most 32 KiB",
        ));
    }
    if meter.reserve_calls(1).is_err() {
        return Err(refusal(
            "budget_exceeded",
            "agent_send(): the run's call budget is exhausted",
        ));
    }
    // Sending into a session is a write: a hook delivery is not retried past it (R3/T7).
    if link.mark_write().await.is_err() {
        return Err(refusal("write_not_marked", WRITE_NOT_MARKED));
    }
    let from = SendAs {
        who: spec.who.clone(),
        caller: spec.caller.clone(),
        channel: RunChannel::Script,
        author: MessageAuthor::script(spec.caller.user_id, link.run_id, script.as_str()),
    };
    match send_message(Arc::new(exec.clone()), &session, &text, from).await {
        Ok(sent) => Ok(json!({
            "message_id": sent.message_id.to_string(),
            "run_id": sent.run_id.map(|r| r.to_string()),
        })),
        Err(SendError::InvalidMessage(m)) => Err(refusal("message_too_large", &m)),
        Err(e) => Err(refusal(e.kind(), &e.message())),
    }
}

/// What `agent_status()` adds for a run of a session: the session's id, phase, turns, last
/// text and continuation window, and `status: "waiting_input"` while it waits for a message.
pub(crate) async fn session_fields(
    link: &RunLink<'_>,
    run_id: uuid::Uuid,
    out: &mut Value,
) -> Result<(), Value> {
    let Some((exec, _, _)) = link.run else {
        return Ok(());
    };
    let internal = |e: crate::store::StoreError| refusal("internal", &e.to_string());
    let Some(s) = exec
        .stores()
        .agent_session()
        .of_run(run_id)
        .await
        .map_err(internal)?
    else {
        return Ok(());
    };
    let current = match s.current_run_id {
        Some(id) => exec
            .stores()
            .run()
            .get(&RunVisibility::All, id)
            .await
            .map_err(internal)?
            .map(|(d, _)| d.summary.status),
        None => None,
    };
    if s.current_run_id == Some(run_id) {
        out["status"] = json!(session_status(current, s.phase));
    }
    out["session_id"] = json!(s.id.to_string());
    out["current_run_id"] = json!(s.current_run_id.map(|r| r.to_string()));
    out["phase"] = json!(s.phase.as_str());
    out["turns"] = json!(s.turns);
    out["last_text"] = json!(s.last_text);
    out["ended_by"] = json!(s.ended_by);
    out["resumable_until"] = json!(s.resumable_until.map(|t| t.to_rfc3339()));
    Ok(())
}
