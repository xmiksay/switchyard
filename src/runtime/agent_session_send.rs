//! A message into a session (roadmap Fáze 8, Rozhodnutí 8/Q3, 8/Q4) — the one path for the UI, the
//! HTTP API and a script's `agent_send`. A live session queues it (at most ten undelivered:
//! `session_busy`) and nudges its run, which delivers it after the current turn. An ended one
//! continues: a **new run** over a **new resolve** of the agent — refused
//! (`session_definition_changed`) unless the approved definition is still the one the session
//! started with — under the full start-time limits of the message's author, resuming the CLI's
//! session on the runner that holds its workspace; the message is that run's first. Who may send
//! is the caller's question (`authz::can_write_agent_session`, or a script's definer rights).

use std::sync::Arc;

use serde_json::json;
use uuid::Uuid;

use crate::authz::Principal;
use crate::model::agent_session::MAX_MESSAGE_BYTES;
use crate::model::{AgentSession, MessageAuthor, Posted, SessionPhase, Slug};
use crate::store::{RunCaller, RunChannel, RunState};

use super::{Executor, RunSpec};

/// Why a message was not taken.
#[derive(Debug, Clone, PartialEq)]
pub enum SendError {
    /// Empty, or larger than 32 KiB.
    InvalidMessage(String),
    /// A draft's session and the sender is not who started it: like a missing session.
    NotFound,
    /// Ten messages already wait.
    Busy,
    /// Ended and not resumable (a draft's, past its workspace's lifetime, never started).
    NotResumable,
    /// The agent's approved definition is not the one the session started with.
    DefinitionChanged,
    /// The author's or the agent's start-time limits (`agent_busy`, `daily_budget_exceeded`).
    Limit(&'static str, String),
    /// This process runs no sessions (the CLI).
    Unsupported,
    Internal(String),
}

impl SendError {
    pub fn kind(&self) -> &'static str {
        match self {
            SendError::InvalidMessage(_) => "invalid_message",
            SendError::NotFound => "not_found",
            SendError::Busy => "session_busy",
            SendError::NotResumable => "session_not_resumable",
            SendError::DefinitionChanged => "session_definition_changed",
            SendError::Limit(kind, _) => kind,
            SendError::Unsupported => "unsupported",
            SendError::Internal(_) => "internal",
        }
    }

    pub fn message(&self) -> String {
        match self {
            SendError::InvalidMessage(m) | SendError::Limit(_, m) | SendError::Internal(m) => {
                m.clone()
            }
            SendError::NotFound => "not_found: no such session".into(),
            SendError::Busy => "session_busy: ten messages already wait for this session".into(),
            SendError::NotResumable => {
                "session_not_resumable: the session ended and cannot continue".into()
            }
            SendError::DefinitionChanged => "session_definition_changed: the agent's \
                 approved definition changed since the session started; start a new one"
                .into(),
            SendError::Unsupported => "sessions run only in the server".into(),
        }
    }
}

/// A message taken.
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    pub message_id: Uuid,
    pub seq: i32,
    /// The run that gets it: the live one, or the continuation it started.
    pub run_id: Option<Uuid>,
    pub continued: bool,
}

/// Who sends, for a continuation's run.
#[derive(Debug, Clone)]
pub struct SendAs {
    pub who: Principal,
    pub caller: RunCaller,
    pub channel: RunChannel,
    pub author: MessageAuthor,
}

/// The status a session shows: its run's, or `waiting_input` while that run waits for a message.
pub fn session_status(run: Option<RunState>, phase: SessionPhase) -> &'static str {
    match run {
        Some(s) if !s.is_terminal() && phase == SessionPhase::WaitingInput => "waiting_input",
        Some(s) => crate::store::state_to_str(s),
        None => phase.as_str(),
    }
}

/// Whether `author` may write into `session`: a draft's session (a test run of a pending
/// version, R6/O6) takes messages only from the user who started it.
pub fn may_send(session: &AgentSession, author: &MessageAuthor) -> bool {
    !session.draft || (author.user_id.is_some() && author.user_id == session.started_by)
}

/// Takes a message for `session` (see the module doc).
pub async fn send(
    exec: Arc<Executor>,
    session: &AgentSession,
    text: &str,
    from: SendAs,
) -> Result<Sent, SendError> {
    if text.trim().is_empty() || text.len() > MAX_MESSAGE_BYTES {
        return Err(SendError::InvalidMessage(format!(
            "invalid_message: a message has 1 to {MAX_MESSAGE_BYTES} bytes"
        )));
    }
    if !may_send(session, &from.author) {
        return Err(SendError::NotFound);
    }
    let internal = |e: crate::store::StoreError| SendError::Internal(e.to_string());
    let sessions = exec.stores().agent_session();
    match sessions
        .post(session.id, &from.author, text)
        .await
        .map_err(internal)?
    {
        Posted::Busy => Err(SendError::Busy),
        Posted::NotResumable => Err(SendError::NotResumable),
        Posted::Queued { message, seq } => {
            if let Some(runs) = &exec.runs {
                runs.nudge(session.id);
            }
            Ok(Sent {
                message_id: message,
                seq,
                run_id: session.current_run_id,
                continued: false,
            })
        }
        Posted::Continue {
            message,
            seq,
            previous_run,
        } => match continue_run(exec.clone(), session, from).await {
            Ok(run_id) => Ok(Sent {
                message_id: message,
                seq,
                run_id: Some(run_id),
                continued: true,
            }),
            Err(e) => {
                if let Err(undo) = sessions
                    .undo_continue(session.id, message, previous_run)
                    .await
                {
                    tracing::error!(error = %undo, session = %session.id, "undoing a continuation failed");
                }
                Err(e)
            }
        },
    }
}

/// Starts the continuation's run (the session was claimed for it).
pub(super) async fn continue_run(
    exec: Arc<Executor>,
    session: &AgentSession,
    from: SendAs,
) -> Result<Uuid, SendError> {
    let Some(runs) = exec.runs.clone() else {
        return Err(SendError::Unsupported);
    };
    let slug: Slug = session
        .agent_slug
        .parse()
        .map_err(|_| SendError::DefinitionChanged)?;
    let plan = crate::resolve::agent::agent_package(exec.stores(), session.scope, &slug)
        .await
        .map_err(|e| match e {
            crate::resolve::ResolveError::AgentNotFound { .. } => SendError::DefinitionChanged,
            other => SendError::Internal(other.to_string()),
        })?;
    if plan.digest != session.definition_digest {
        return Err(SendError::DefinitionChanged);
    }
    let planned = plan
        .agents
        .get(&slug)
        .cloned()
        .ok_or(SendError::DefinitionChanged)?;
    let limits = |(kind, message): (&'static str, String)| match kind {
        "internal" => SendError::Internal(message),
        kind => SendError::Limit(kind, message),
    };
    let author = from.author.user_id;
    exec.agent_limits(&planned, author, None)
        .await
        .map_err(limits)?;
    let spec = RunSpec {
        plan: Arc::new(plan),
        tool: slug.as_str().to_owned(),
        args: json!({}),
        who: from.who,
        caller: from.caller,
        delegation: crate::credential::Delegation::None,
        channel: continuation_channel(&exec, session, from.channel).await?,
        parent: None,
        trigger: None,
    };
    let started = exec
        .start(&spec)
        .await
        .map_err(|e| SendError::Internal(e.to_string()))?;
    let run_id = started.id;
    // Again now its row exists, like a first run's start: racing continuations count each
    // other, so a race refuses rather than overruns `max_concurrent` or a budget.
    if let Err(refusal) = exec.agent_limits(&planned, author, Some(run_id)).await {
        fail_unlaunched(&exec, &started, &refusal.1).await;
        return Err(limits(refusal));
    }
    // Not attached, the run would open a session of its own (as a first run, under the
    // message's author) and the message would never reach this one: it ends here, failed, and
    // the caller undoes the claim.
    if let Err(e) = exec
        .stores()
        .agent_session()
        .attach_run(session.id, run_id)
        .await
    {
        tracing::error!(error = %e, session = %session.id, "attaching a continuation failed");
        let why = "the continuation could not join its session";
        fail_unlaunched(&exec, &started, why).await;
        return Err(SendError::Internal(format!(
            "internal: the continuation could not join its session: {e}"
        )));
    }
    runs.launch_started(exec, spec, started);
    Ok(run_id)
}

/// A continuation's channel: `test` when the session's first run (its id) was a test
/// (`agent.test`, the UI's test run) — trying an agent out stays a try however it is continued,
/// so the Errors section (`store::error_events_sql`'s `NOT_A_TRY`, m0025's index) leaves it out;
/// else the sender's. A draft's session never continues (`AgentSessionStore::post`). Nothing
/// else keys on a session run's channel: the tester's read of a test run needs
/// `session_id IS NULL`, and the agent's limits count every run.
async fn continuation_channel(
    exec: &Executor,
    session: &AgentSession,
    sender: RunChannel,
) -> Result<RunChannel, SendError> {
    let first = exec
        .stores()
        .run()
        .channel_of(session.id)
        .await
        .map_err(|e| SendError::Internal(e.to_string()))?;
    Ok(if first == Some(RunChannel::Test) {
        RunChannel::Test
    } else {
        sender
    })
}

/// Ends a started run that will never be launched: `failed`, outcome `error`.
async fn fail_unlaunched(exec: &Executor, started: &super::run::Started, why: &str) {
    let extra = json!({"kind": "internal", "message": why});
    let (finish, _) = super::recorder::run_finish(
        RunState::Failed,
        Some(crate::store::RunOutcome::Error),
        None,
        &[],
        &started.meter,
        None,
        Some(extra),
    );
    if let Err(e) = exec.stores().run().finish(started.id, &finish, &[]).await {
        tracing::error!(error = %e, run_id = %started.id, "failing an unlaunched continuation failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(draft: bool, started_by: Option<Uuid>) -> AgentSession {
        let now = chrono::Utc::now();
        AgentSession {
            id: Uuid::nil(),
            scope: crate::model::Scope::Space,
            agent_slug: "a".into(),
            definition_digest: String::new(),
            draft,
            started_by,
            started_by_script: None,
            cli_session_id: None,
            runner_id: None,
            current_run_id: None,
            phase: SessionPhase::WaitingInput,
            ended_by: None,
            turns: 0,
            cost_usd: 0.0,
            idle_timeout_ms: 0,
            workspace_ttl_ms: 0,
            idle_deadline_at: None,
            resumable_until: None,
            last_text: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn a_draft_session_takes_messages_only_from_its_starter() {
        let (me, other) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let draft = session(true, Some(me));
        assert!(may_send(&draft, &MessageAuthor::user(Some(me))));
        assert!(!may_send(&draft, &MessageAuthor::user(Some(other))));
        assert!(!may_send(&draft, &MessageAuthor::user(None)));
        assert!(!may_send(&session(true, None), &MessageAuthor::user(None)));
        let approved = session(false, Some(me));
        assert!(may_send(&approved, &MessageAuthor::user(Some(other))));
        assert!(may_send(&approved, &MessageAuthor::user(None)));
    }
}
