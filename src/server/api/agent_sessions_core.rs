//! What the session routes share (roadmap Fáze 8) — the bearer API (`v1::agent_sessions`) and
//! its cookie mirror for the SPA (`agent_sessions`) call the same functions:
//!
//! - [`start_agent`]: an agent's run (`authz::can_start_agent`, args, plan, start-time limits),
//!   every refusal before a run exists; for a session agent [`await_session`] waits until the
//!   run wrote its session (or ended without one — refused arguments).
//! - [`find`]: a session of an agent the caller may read (`can_read_agent_session`: the agent's
//!   readers and the session's writers) — anything else is "not found", like a missing one.
//! - [`view`]: its state, runs and messages (a message's text cut to 4 KiB).
//! - [`send_as`] and [`stop`].

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use uuid::Uuid;

use crate::agent::chat;
use crate::model::{AgentSession, MessageAuthor, Slug};
use crate::runtime::agent_session_send::{SendAs, session_status};
use crate::runtime::registry::RunHandle;
use crate::runtime::{RunSpec, agent_session::session_value};
use crate::server::identity::Caller;
use crate::server::state::AppState;
use crate::store::{RunChannel, RunState, RunVisibility, StoreError};

/// The longest text of a message a view shows.
const VIEW_TEXT_BYTES: usize = 4096;
/// How long a start waits for its run to write the session row.
const SESSION_WITHIN: Duration = Duration::from_secs(10);

/// Why an agent was not started.
pub(crate) enum StartError {
    NotFound,
    BadArgs(String),
    /// The agent does not plan.
    Invalid(String),
    /// `agent_busy`, `daily_budget_exceeded`, `invalid_definition`.
    Limit(&'static str, String),
    /// A session was asked of a oneshot agent.
    NotASession,
    Internal,
}

/// A started agent run: its handle and whether it is a session's.
pub(crate) struct StartedAgent {
    pub handle: RunHandle,
    pub session: bool,
}

pub(crate) async fn start_agent(
    state: &AppState,
    caller: &Caller,
    agent: &str,
    args: Value,
    channel: RunChannel,
    require_session: bool,
) -> Result<StartedAgent, StartError> {
    let slug: Slug = agent.parse().map_err(|_| StartError::NotFound)?;
    let stores = state.stores();
    let scope = match stores.agent().scope_of(&slug).await {
        Ok(Some(scope)) => scope,
        Ok(None) => return Err(StartError::NotFound),
        Err(e) => {
            tracing::error!(error = %e, "api: looking up an agent failed");
            return Err(StartError::Internal);
        }
    };
    if !crate::authz::can_start_agent(&caller.principal, &scope, &slug) {
        return Err(StartError::NotFound);
    }
    crate::runtime::agent::parse_args(&args).map_err(StartError::BadArgs)?;
    let plan = match crate::resolve::agent::agent_package(&stores, scope, &slug).await {
        Ok(p) => Arc::new(p),
        Err(crate::resolve::ResolveError::AgentNotFound { .. }) => {
            return Err(StartError::NotFound);
        }
        Err(e) => return Err(StartError::Invalid(e.to_string())),
    };
    let exec = state.executor();
    let planned = plan.agents.get(&slug).ok_or(StartError::NotFound)?;
    let session = planned.def.spec.is_session();
    if require_session && !session {
        return Err(StartError::NotASession);
    }
    if let Err((kind, message)) = exec
        .agent_limits(planned, caller.principal.user_id(), None)
        .await
    {
        return Err(match kind {
            "internal" => StartError::Internal,
            kind => StartError::Limit(kind, message),
        });
    }
    let spec = RunSpec {
        plan,
        tool: slug.as_str().to_owned(),
        args,
        who: caller.principal.clone(),
        caller: caller.run_caller(),
        delegation: crate::credential::Delegation::None,
        channel,
        parent: None,
        trigger: None,
    };
    let handle = state.runs.launch(exec, spec).await.map_err(|e| {
        tracing::error!(error = %e, "api: starting an agent failed");
        StartError::Internal
    })?;
    if session {
        await_session(state, handle.id()).await;
    }
    Ok(StartedAgent { handle, session })
}

/// Waits (bounded) until session run `run_id` wrote its session or ended without one.
pub(crate) async fn await_session(state: &AppState, run_id: Uuid) {
    let until = Instant::now() + SESSION_WITHIN;
    let stores = state.stores();
    while Instant::now() < until {
        if matches!(stores.agent_session().get(run_id).await, Ok(Some(_))) {
            return;
        }
        if let Ok(Some((d, _))) = stores.run().get(&RunVisibility::All, run_id).await
            && d.summary.status.is_terminal()
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A session the caller may read or write, with what they may do.
pub(crate) struct Found {
    pub session: AgentSession,
    pub can_read: bool,
    pub can_write: bool,
}

pub(crate) async fn find(
    state: &AppState,
    caller: &Caller,
    agent: &str,
    id: Uuid,
) -> Result<Option<Found>, StoreError> {
    let Ok(slug) = agent.parse::<Slug>() else {
        return Ok(None);
    };
    let Some(session) = state.stores().agent_session().get(id).await? else {
        return Ok(None);
    };
    if session.agent_slug != slug.as_str() {
        return Ok(None);
    }
    let p = &caller.principal;
    let can_read = crate::authz::can_read_agent_session(p, &session.scope, &slug);
    let can_write = crate::authz::can_write_agent_session(p, &session.scope, &slug);
    Ok(can_read.then_some(Found {
        session,
        can_read,
        can_write,
    }))
}

/// The session's current run: its state, deadline and start.
async fn current_run(
    state: &AppState,
    s: &AgentSession,
) -> Result<Option<(RunState, Value)>, StoreError> {
    let Some(id) = s.current_run_id else {
        return Ok(None);
    };
    let run = state.stores().run().get(&RunVisibility::All, id).await?;
    Ok(run.map(|(d, _)| {
        let started = d.summary.created_at;
        (
            d.summary.status,
            json!({"run_id": id, "started_at": started}),
        )
    }))
}

/// A session as the API shows it.
pub(crate) async fn view(state: &AppState, found: &Found) -> Result<Value, StoreError> {
    let s = &found.session;
    let sessions = state.stores().agent_session();
    let run = current_run(state, s).await?;
    let status = session_status(run.as_ref().map(|(st, _)| *st), s.phase);
    let runs = sessions.runs(s.id).await?;
    let messages: Vec<Value> = sessions
        .messages(s.id)
        .await?
        .into_iter()
        .map(|m| {
            json!({
                "message_id": m.id,
                "seq": m.seq,
                "author": m.author,
                "text": chat::cut(&m.text, VIEW_TEXT_BYTES),
                "truncated": m.text.len() > VIEW_TEXT_BYTES,
                "run_id": m.run_id,
                "delivered_at": m.delivered_at,
                "answered_turn": m.answered_turn,
                "cost_usd": m.cost_usd,
                "created_at": m.created_at,
            })
        })
        .collect();
    let max_duration_ms = match s.agent_slug.parse::<Slug>() {
        Ok(slug) => state
            .stores()
            .agent()
            .get(s.scope, &slug)
            .await?
            .map(|a| a.spec.max_duration_ms),
        Err(_) => None,
    };
    Ok(json!({
        "session_id": s.id,
        "agent": s.agent_slug,
        "status": status,
        "phase": s.phase,
        "ended_by": s.ended_by,
        "turns": s.turns,
        "cost_usd": s.cost_usd,
        "last_text": s.last_text,
        "draft": s.draft,
        "idle_timeout_ms": s.idle_timeout_ms,
        "idle_deadline_at": s.idle_deadline_at,
        "max_duration_ms": max_duration_ms,
        "resumable_until": s.resumable_until,
        "current_run": run.map(|(_, r)| r),
        "current_run_id": s.current_run_id,
        "runs": runs,
        "messages": messages,
        "value": (s.phase == crate::model::SessionPhase::Ended)
            .then(|| session_value(s, s.ended_by.as_deref().unwrap_or(""))),
        "created_at": s.created_at,
        "updated_at": s.updated_at,
        "can_write": found.can_write,
    }))
}

/// Who a caller sends a message as.
pub(crate) fn send_as(caller: &Caller, channel: RunChannel) -> SendAs {
    SendAs {
        who: caller.principal.clone(),
        caller: caller.run_caller(),
        channel,
        author: MessageAuthor::user(caller.principal.user_id()),
    }
}

/// Stops the session's current run (Stop): it ends `cancelled`, the session may continue.
pub(crate) async fn stop(state: &AppState, s: &AgentSession) -> Result<Option<Uuid>, StoreError> {
    let Some(run) = s.current_run_id else {
        return Ok(None);
    };
    let root = state
        .stores()
        .run()
        .request_cancel(&RunVisibility::All, run)
        .await?;
    if let Some(root) = root {
        state.runs.cancel(root);
    }
    Ok(root)
}

/// A message's body: `{text}`, its text at most 32 KiB (`413`).
pub(crate) fn message_text(body: &[u8]) -> Result<String, (axum::http::StatusCode, Value)> {
    use axum::http::StatusCode;
    let bad = |status, error: &str, message: &str| {
        Err((status, json!({"error": error, "message": message})))
    };
    let v: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => {
            return bad(
                StatusCode::BAD_REQUEST,
                "invalid_message",
                "the body is {text}",
            );
        }
    };
    let Some(text) = v.get("text").and_then(Value::as_str) else {
        return bad(
            StatusCode::BAD_REQUEST,
            "invalid_message",
            "the body is {text}",
        );
    };
    if text.len() > crate::model::agent_session::MAX_MESSAGE_BYTES {
        return bad(
            StatusCode::PAYLOAD_TOO_LARGE,
            "message_too_large",
            "a message holds at most 32 KiB",
        );
    }
    Ok(text.to_owned())
}

/// The answer to a message.
pub(crate) fn sent_response(
    r: Result<
        crate::runtime::agent_session_send::Sent,
        crate::runtime::agent_session_send::SendError,
    >,
) -> (axum::http::StatusCode, Value) {
    use crate::runtime::agent_session_send::SendError;
    use axum::http::StatusCode;
    match r {
        Ok(s) => (
            StatusCode::ACCEPTED,
            json!({"message_id": s.message_id, "seq": s.seq, "run_id": s.run_id, "continued": s.continued}),
        ),
        Err(e) => {
            let status = match &e {
                SendError::NotFound => {
                    return (StatusCode::NOT_FOUND, json!({"error": "not_found"}));
                }
                SendError::InvalidMessage(_) => StatusCode::BAD_REQUEST,
                SendError::Busy => StatusCode::TOO_MANY_REQUESTS,
                SendError::NotResumable | SendError::DefinitionChanged => StatusCode::CONFLICT,
                SendError::Limit("agent_busy", _) => StatusCode::CONFLICT,
                SendError::Limit("daily_budget_exceeded", _) => StatusCode::TOO_MANY_REQUESTS,
                SendError::Limit(..) => StatusCode::UNPROCESSABLE_ENTITY,
                SendError::Unsupported | SendError::Internal(_) => {
                    if let SendError::Internal(m) = &e {
                        tracing::error!(error = %m, "a session message failed");
                    }
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        json!({"error": "internal"}),
                    );
                }
            };
            (status, json!({"error": e.kind(), "message": e.message()}))
        }
    }
}
