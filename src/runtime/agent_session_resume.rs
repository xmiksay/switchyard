//! Auto-continue (roadmap Fáze 8, Rozhodnutí 8): a message the runner got just as the idle
//! timeout closed the session's stdin never opened a turn; settling the session queues it again
//! (`AgentSessionStore::settle`). The server then continues the session for it — a new run, the
//! same path as a message into an ended session ([`continue_run`]: new resolve, digest check,
//! the author's start-time limits, `--resume`) — on behalf of the message's author, checked as if
//! they sent it now:
//!
//! - a user: the account gate ([`crate::runtime::AccountGate`]) and
//!   `authz::can_write_agent_session`;
//! - a script (`agent_send`): still the session's starter with the agent in its approved
//!   manifest, and whoever ran it still may act — its user through the gate, or its hook or
//!   schedule still there and enabled (the CLI always may). A script run by a space token is
//!   not continued for.
//!
//! Only a session that ended by its idle timeout and may still continue is continued; any other
//! end (Stop, timeout, budget, a revoked token, …) or a refusal leaves the message queued and
//! visible, for the session's next message as before. The claim is the same row lock a message
//! into an ended session takes (`AgentSessionStore::claim_queued`), so a racing send and this
//! start one run between them; the run delivers every queued message, oldest first, one per turn.

use std::sync::Arc;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::authz::Principal;
use crate::model::{AgentMessage, AgentSession, SessionPhase, Slug};
use crate::store::{RunCaller, RunCallerKind, RunChannel, RunDetail, RunVisibility};

use super::Executor;
use super::agent_session_send::{SendAs, continue_run, may_send};

/// Continues session `session_id` for its oldest queued message, if it waits for one (see the
/// module doc). Never fails its caller: a refusal leaves the message queued.
pub async fn continue_queued(exec: Arc<Executor>, session_id: Uuid) {
    if let Err(e) = try_continue(exec, session_id).await {
        tracing::error!(error = %e, session = %session_id, "continuing a session for its queued message failed");
    }
}

/// Whether `s` ended by its idle timeout and may still continue.
fn waits_for_continuation(s: &AgentSession, now: DateTime<Utc>) -> bool {
    s.phase == SessionPhase::Ended
        && s.ended_by.as_deref() == Some("idle")
        && !s.draft
        && s.resumable_until.is_some_and(|until| until > now)
}

async fn try_continue(exec: Arc<Executor>, session_id: Uuid) -> Result<()> {
    let sessions = exec.stores().agent_session();
    let Some(session) = sessions
        .get(session_id)
        .await
        .context("reading the session")?
    else {
        return Ok(());
    };
    if !waits_for_continuation(&session, Utc::now()) {
        return Ok(());
    }
    let Some(message) = sessions
        .next_pending(session_id)
        .await
        .context("reading the session's queue")?
    else {
        return Ok(());
    };
    let Some(from) = sender(&exec, &session, &message).await? else {
        tracing::info!(session = %session_id, message = %message.id, "a queued message's author may not continue the session; it stays queued");
        return Ok(());
    };
    let Some(previous_run) = sessions
        .claim_queued(session_id, message.id)
        .await
        .context("claiming the session")?
    else {
        return Ok(());
    };
    match continue_run(exec.clone(), &session, from).await {
        Ok(run_id) => {
            tracing::info!(session = %session_id, run_id = %run_id, "session continued for its queued message");
        }
        Err(e) => {
            tracing::info!(session = %session_id, refusal = e.kind(), "a session was not continued for its queued message; it stays queued");
            sessions
                .release_claim(session_id, previous_run)
                .await
                .context("releasing the claim")?;
        }
    }
    Ok(())
}

/// Who `m` is sent as now, or `None` if its author may no longer write into `session`.
async fn sender(
    exec: &Executor,
    session: &AgentSession,
    m: &AgentMessage,
) -> Result<Option<SendAs>> {
    let Ok(agent) = session.agent_slug.parse::<Slug>() else {
        return Ok(None);
    };
    if !may_send(session, &m.author) {
        return Ok(None);
    }
    let found = match m.author.kind {
        "script" => script_sender(exec, session, m, &agent).await?,
        _ => user_sender(exec, session, m, &agent).await?,
    };
    Ok(found.map(|(who, caller, channel)| SendAs {
        who,
        caller,
        channel,
        author: m.author.clone(),
    }))
}

type Sender = (Principal, RunCaller, RunChannel);

/// The user's current principal through the account gate.
async fn gate(exec: &Executor, user: Uuid) -> Result<Option<Principal>> {
    match &exec.account_gate {
        Some(gate) => gate(user).await.context("checking the author's account"),
        None => Ok(None),
    }
}

async fn run_detail(exec: &Executor, run: Option<Uuid>) -> Result<Option<RunDetail>> {
    let Some(run) = run else {
        return Ok(None);
    };
    let found = exec
        .stores()
        .run()
        .get(&RunVisibility::All, run)
        .await
        .context("reading a run")?;
    Ok(found.map(|(d, _)| d))
}

fn caller_of(d: &RunDetail) -> RunCaller {
    RunCaller {
        kind: d.caller_kind,
        id: d.caller_id.clone(),
        user_id: d.summary.initiator_user_id,
        token_id: d.summary.initiator_token_id,
    }
}

async fn user_sender(
    exec: &Executor,
    session: &AgentSession,
    m: &AgentMessage,
    agent: &Slug,
) -> Result<Option<Sender>> {
    let Some(user) = m.author.user_id else {
        return Ok(None);
    };
    let Some(who) = gate(exec, user).await? else {
        return Ok(None);
    };
    if !crate::authz::can_write_agent_session(&who, &session.scope, agent) {
        return Ok(None);
    }
    // How the author last showed up, when they started the run that ended; else their session.
    let caller = match run_detail(exec, session.current_run_id).await? {
        Some(d) if d.summary.initiator_user_id == Some(user) => caller_of(&d),
        _ => RunCaller {
            kind: RunCallerKind::Session,
            id: user.to_string(),
            user_id: Some(user),
            token_id: None,
        },
    };
    Ok(Some((who, caller, RunChannel::Http)))
}

async fn script_sender(
    exec: &Executor,
    session: &AgentSession,
    m: &AgentMessage,
    agent: &Slug,
) -> Result<Option<Sender>> {
    let (Some(script), Some(run)) = (m.author.script.as_deref(), m.author.run_id) else {
        return Ok(None);
    };
    let Ok(slug) = script.parse::<Slug>() else {
        return Ok(None);
    };
    if session.started_by_script.as_deref() != Some(script) {
        return Ok(None);
    }
    // The approved script, as `agent_send` would see it now.
    let stores = exec.stores();
    let Ok(plan) = crate::resolve::build_script_plan(stores, session.scope, &slug).await else {
        return Ok(None);
    };
    if plan.draft.is_some() || !super::script_agent::manifest_has(&plan, &slug, agent) {
        return Ok(None);
    }
    let Some(d) = run_detail(exec, Some(run)).await? else {
        return Ok(None);
    };
    let trigger = || d.caller_id.parse::<Slug>().ok();
    let who = match d.caller_kind {
        RunCallerKind::Hook => match trigger() {
            Some(t) => stores
                .hook()
                .get(&t)
                .await
                .context("reading the hook")?
                .filter(|h| h.enabled)
                .map(|h| Principal::space_trigger(h.id)),
            None => None,
        },
        RunCallerKind::Schedule => match trigger() {
            Some(t) => stores
                .schedule()
                .get(&t)
                .await
                .context("reading the schedule")?
                .filter(|s| s.enabled)
                .map(|s| Principal::space_trigger(s.id)),
            None => None,
        },
        RunCallerKind::Cli => Some(Principal::cli()),
        _ if d.summary.initiator_token_id.is_some() => None,
        _ => match d.summary.initiator_user_id {
            Some(user) => gate(exec, user).await?,
            None => None,
        },
    };
    Ok(who.map(|who| (who, caller_of(&d), RunChannel::Script)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(phase: SessionPhase, ended_by: Option<&str>, draft: bool) -> AgentSession {
        let now = Utc::now();
        AgentSession {
            id: Uuid::nil(),
            scope: crate::model::Scope::Space,
            agent_slug: "a".into(),
            definition_digest: String::new(),
            draft,
            started_by: None,
            started_by_script: None,
            cli_session_id: Some("c".into()),
            runner_id: None,
            current_run_id: None,
            phase,
            ended_by: ended_by.map(str::to_owned),
            turns: 1,
            cost_usd: 0.0,
            idle_timeout_ms: 0,
            workspace_ttl_ms: 0,
            idle_deadline_at: None,
            resumable_until: Some(now + chrono::Duration::minutes(5)),
            last_text: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn only_an_idle_end_that_may_continue_waits_for_a_continuation() {
        let now = Utc::now();
        let idle = session(SessionPhase::Ended, Some("idle"), false);
        assert!(waits_for_continuation(&idle, now));
        for other in ["stop", "timeout", "budget", "exited", "interrupted"] {
            let s = session(SessionPhase::Ended, Some(other), false);
            assert!(!waits_for_continuation(&s, now), "{other}");
        }
        assert!(!waits_for_continuation(
            &session(SessionPhase::Ended, Some("idle"), true),
            now
        ));
        assert!(!waits_for_continuation(
            &session(SessionPhase::Starting, Some("idle"), false),
            now
        ));
        let mut expired = idle.clone();
        expired.resumable_until = Some(now - chrono::Duration::seconds(1));
        assert!(!waits_for_continuation(&expired, now));
        expired.resumable_until = None;
        assert!(!waits_for_continuation(&expired, now));
    }
}
