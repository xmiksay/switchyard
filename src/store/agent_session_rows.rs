//! The rows of `agent_sessions` / `agent_messages` as `model::` values, a turn's end, and the
//! sweeps over them (split from `agent_session.rs`, Fáze 8): settling the sessions whose run
//! ended, and retention.

use chrono::{DateTime, FixedOffset, Utc};
use sea_orm::{ConnectionTrait, DatabaseBackend, QueryResult, Statement, TransactionTrait};
use uuid::Uuid;

use super::agent_session::AgentSessionStore;
use super::stmt;
use super::{StoreError, db_err};
use crate::model::{AgentMessage, AgentSession, MessageAuthor, Scope, SessionPhase};
use crate::runner::protocol::TurnReport;

pub(super) const SESSION_COLS: &str = "id, owner_id, agent_slug, definition_digest, draft, \
     started_by, started_by_script, cli_session_id, runner_id, current_run_id, phase, ended_by, \
     turns, cost_usd::float8 AS cost_usd, idle_timeout_ms, workspace_ttl_ms, idle_deadline_at, \
     resumable_until, last_text, created_at, updated_at";

pub(super) const MESSAGE_COLS: &str = "id, session_id, run_id, seq, author_kind, author_user_id, \
     author_run_id, author_script, text, delivered_at, answered_turn, \
     cost_usd::float8 AS cost_usd, created_at";

const CTX: &str = "agent_session::row";

fn time(r: &QueryResult, col: &str) -> Result<DateTime<Utc>, StoreError> {
    Ok(r.try_get::<DateTime<FixedOffset>>("", col)
        .map_err(db_err(CTX))?
        .with_timezone(&Utc))
}

fn opt_time(r: &QueryResult, col: &str) -> Result<Option<DateTime<Utc>>, StoreError> {
    Ok(r.try_get::<Option<DateTime<FixedOffset>>>("", col)
        .map_err(db_err(CTX))?
        .map(|t| t.with_timezone(&Utc)))
}

pub(super) fn session(r: &QueryResult) -> Result<AgentSession, StoreError> {
    let get = |c: &str| r.try_get::<Option<String>>("", c).map_err(db_err(CTX));
    let phase: String = r.try_get("", "phase").map_err(db_err(CTX))?;
    Ok(AgentSession {
        id: r.try_get("", "id").map_err(db_err(CTX))?,
        scope: Scope::from_owner(r.try_get("", "owner_id").map_err(db_err(CTX))?),
        agent_slug: r.try_get("", "agent_slug").map_err(db_err(CTX))?,
        definition_digest: r.try_get("", "definition_digest").map_err(db_err(CTX))?,
        draft: r.try_get("", "draft").map_err(db_err(CTX))?,
        started_by: r.try_get("", "started_by").map_err(db_err(CTX))?,
        started_by_script: get("started_by_script")?,
        cli_session_id: get("cli_session_id")?,
        runner_id: r.try_get("", "runner_id").map_err(db_err(CTX))?,
        current_run_id: r.try_get("", "current_run_id").map_err(db_err(CTX))?,
        phase: SessionPhase::parse(&phase)
            .ok_or_else(|| StoreError::Malformed(format!("session phase {phase:?}")))?,
        ended_by: get("ended_by")?,
        turns: r.try_get("", "turns").map_err(db_err(CTX))?,
        cost_usd: r.try_get("", "cost_usd").map_err(db_err(CTX))?,
        idle_timeout_ms: r.try_get("", "idle_timeout_ms").map_err(db_err(CTX))?,
        workspace_ttl_ms: r.try_get("", "workspace_ttl_ms").map_err(db_err(CTX))?,
        idle_deadline_at: opt_time(r, "idle_deadline_at")?,
        resumable_until: opt_time(r, "resumable_until")?,
        last_text: get("last_text")?,
        created_at: time(r, "created_at")?,
        updated_at: time(r, "updated_at")?,
    })
}

pub(super) fn message(r: &QueryResult) -> Result<AgentMessage, StoreError> {
    let kind: String = r.try_get("", "author_kind").map_err(db_err(CTX))?;
    let user_id = r.try_get("", "author_user_id").map_err(db_err(CTX))?;
    let author = match kind.as_str() {
        "script" => MessageAuthor {
            kind: "script",
            user_id,
            run_id: r.try_get("", "author_run_id").map_err(db_err(CTX))?,
            script: r.try_get("", "author_script").map_err(db_err(CTX))?,
        },
        _ => MessageAuthor::user(user_id),
    };
    Ok(AgentMessage {
        id: r.try_get("", "id").map_err(db_err(CTX))?,
        session_id: r.try_get("", "session_id").map_err(db_err(CTX))?,
        run_id: r.try_get("", "run_id").map_err(db_err(CTX))?,
        seq: r.try_get("", "seq").map_err(db_err(CTX))?,
        author,
        text: r.try_get("", "text").map_err(db_err(CTX))?,
        delivered_at: opt_time(r, "delivered_at")?,
        answered_turn: r.try_get("", "answered_turn").map_err(db_err(CTX))?,
        cost_usd: r.try_get("", "cost_usd").map_err(db_err(CTX))?,
        created_at: time(r, "created_at")?,
    })
}

/// Ends every session whose current run ended (`$1`: only that run's). Why: the body's reason
/// if it gave one, else the run's state. It may continue — for `workspace_ttl` — when the CLI
/// named its session and a runner holds the workspace, unless it is a draft's, never got a
/// working process (`setup_failed`, `runner_not_logged_in`, `session_gone`) or ran on the k8s pool
/// (Rozhodnutí 9: the workspace went with the pod). A session claimed for a continuation
/// (`starting` with its old run and window, `AgentSessionStore::post`) is left alone for two
/// minutes; past them nothing will attach a run, and it ends again with the reason and window
/// it had.
const SETTLE: &str = "UPDATE agent_sessions s SET \
       phase = 'ended', \
       ended_by = COALESCE(s.ended_by, CASE r.status \
         WHEN 'cancelled' THEN 'stop' WHEN 'timed_out' THEN 'timeout' \
         WHEN 'interrupted' THEN 'interrupted' WHEN 'expired' THEN 'expired' \
         WHEN 'succeeded' THEN 'exited' \
         ELSE COALESCE(r.exec->>'error_kind', 'failed') END), \
       runner_id = COALESCE(r.runner_id, s.runner_id), \
       idle_deadline_at = NULL, \
       resumable_until = CASE WHEN s.phase = 'starting' AND s.resumable_until IS NOT NULL \
           THEN s.resumable_until \
         WHEN NOT s.draft AND s.cli_session_id IS NOT NULL \
           AND COALESCE(r.runner_id, s.runner_id) IS NOT NULL \
           AND NOT EXISTS (SELECT 1 FROM runners k \
                 WHERE k.id = COALESCE(r.runner_id, s.runner_id) AND k.kind = 'k8s') \
           AND COALESCE(s.ended_by, r.exec->>'error_kind', '') \
               NOT IN ('setup_failed', 'runner_not_logged_in', 'session_gone') \
         THEN now() + s.workspace_ttl_ms * interval '1 millisecond' END, \
       updated_at = now() \
     FROM runs r \
     WHERE r.id = s.current_run_id AND s.phase <> 'ended' \
       AND r.status NOT IN ('queued', 'dispatched', 'running') \
       AND ($1::uuid IS NULL OR r.id = $1) \
       AND NOT (s.phase = 'starting' AND s.resumable_until IS NOT NULL \
                AND s.updated_at > now() - interval '2 minutes') \
     RETURNING s.id";

impl AgentSessionStore {
    /// A turn ended: counted, its cost charged to the session, the run and the message that
    /// opened it; the session waits for input until its idle deadline.
    pub async fn record_turn(
        &self,
        session_id: Uuid,
        run_id: Uuid,
        report: &TurnReport,
    ) -> Result<(), StoreError> {
        let ctx = "agent_session::record_turn";
        let cost = report.cost_usd.unwrap_or(0.0);
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        let turn = txn
            .query_one(stmt(
                "UPDATE agent_sessions SET turns = turns + 1, cost_usd = cost_usd + $2, \
                   last_text = COALESCE($3, last_text), \
                   cli_session_id = COALESCE($4, cli_session_id), phase = 'waiting_input', \
                   idle_deadline_at = now() + idle_timeout_ms * interval '1 millisecond', \
                   updated_at = now() WHERE id = $1 RETURNING turns",
                vec![
                    session_id.into(),
                    cost.into(),
                    report.text.clone().into(),
                    report.session_id.clone().into(),
                ],
            ))
            .await
            .map_err(db_err(ctx))?
            .ok_or(StoreError::NotFound)?
            .try_get::<i32>("", "turns")
            .map_err(db_err(ctx))?;
        txn.execute(stmt(
            "UPDATE agent_messages SET cost_usd = COALESCE(cost_usd, 0) + $3 \
             WHERE session_id = $1 AND answered_turn = $2",
            vec![session_id.into(), turn.into(), cost.into()],
        ))
        .await
        .map_err(db_err(ctx))?;
        txn.execute(stmt(
            "UPDATE runs SET cost_usd = COALESCE(cost_usd, 0) + $2 WHERE id = $1",
            vec![run_id.into(), cost.into()],
        ))
        .await
        .map_err(db_err(ctx))?;
        txn.commit().await.map_err(db_err(ctx))
    }

    /// A message its process never got (the stdin was closed already): queued again, as if
    /// never delivered, for the session's next run.
    pub async fn undeliver(&self, message: Uuid) -> Result<(), StoreError> {
        self.db
            .execute(stmt(
                "UPDATE agent_messages SET delivered_at = NULL, answered_turn = NULL, \
                   run_id = NULL WHERE id = $1",
                vec![message.into()],
            ))
            .await
            .map_err(db_err("agent_session::undeliver"))?;
        Ok(())
    }

    /// Why the session's run ended, as its body saw it (kept unless already set).
    pub async fn set_ended_by(&self, session_id: Uuid, ended_by: &str) -> Result<(), StoreError> {
        self.db
            .execute(stmt(
                "UPDATE agent_sessions SET ended_by = COALESCE(ended_by, $2), updated_at = now() \
                 WHERE id = $1",
                vec![session_id.into(), ended_by.to_owned().into()],
            ))
            .await
            .map_err(db_err("agent_session::set_ended_by"))?;
        Ok(())
    }

    /// Settles the session of `run_id` (`None`: of every ended run — after a restart, and on the
    /// supervisor's sweep). A message the runner got just as the idle timeout closed the
    /// session's stdin never opened a turn: it is queued again for the next run. Returns the
    /// sessions settled.
    pub async fn settle(&self, run_id: Option<Uuid>) -> Result<Vec<Uuid>, StoreError> {
        let ctx = "agent_session::settle";
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        let rows = txn
            .query_all(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                SETTLE,
                vec![run_id.into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        let ids: Vec<Uuid> = rows
            .iter()
            .map(|r| r.try_get("", "id").map_err(db_err(ctx)))
            .collect::<Result<_, _>>()?;
        if !ids.is_empty() {
            txn.execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE agent_messages m SET delivered_at = NULL, answered_turn = NULL, \
                   run_id = NULL \
                 FROM agent_sessions s \
                 WHERE m.session_id = s.id AND s.id = ANY($1) AND s.ended_by = 'idle' \
                   AND m.delivered_at IS NOT NULL AND m.answered_turn > s.turns",
                vec![ids.clone().into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        }
        txn.commit().await.map_err(db_err(ctx))?;
        Ok(ids)
    }

    /// Deletes ended sessions (and their messages) untouched for `days` (`0`: keep), unless one
    /// may still continue: its workspace outlives a retention shorter than `workspace_ttl`.
    pub async fn purge(&self, days: u32) -> Result<u64, StoreError> {
        if days == 0 {
            return Ok(0);
        }
        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "DELETE FROM agent_sessions WHERE phase = 'ended' \
                   AND updated_at < now() - $1 * interval '1 day' \
                   AND (resumable_until IS NULL OR resumable_until < now())",
                vec![i64::from(days).into()],
            ))
            .await
            .map_err(db_err("agent_session::purge"))?;
        Ok(res.rows_affected())
    }
}
