//! [`AgentSessionStore`] (roadmap Fáze 8): agent sessions and their messages, raw SQL over m0010.
//!
//! A session's row is written with its first run (its id is that run's); a message is queued
//! (`delivered_at` NULL) and delivered one at a time, each after the previous turn ended; a turn's
//! cost goes to the session, its run and the message that opened it. A run's end **settles** its
//! session ([`AgentSessionStore::settle`]): `ended`, why (the body's own reason, else the run's
//! state), on which runner the workspace lies and until when it may continue. A message into an
//! ended session claims it for a continuation under the row's lock, so two racing messages start
//! one run.

use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, QueryResult, Statement, TransactionTrait,
};
use uuid::Uuid;

use super::agent_session_rows::{SESSION_COLS, message, session};
use super::{StoreError, db_err};
use crate::model::agent_session::{MAX_QUEUED_MESSAGES, NewSession, Posted};
use crate::model::{AgentMessage, AgentSession, MessageAuthor};

pub(super) fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

#[derive(Clone)]
pub struct AgentSessionStore {
    pub(super) db: DatabaseConnection,
}

/// The `INSERT` of one message (`$1` session, `$2` seq, then the author, `$7` text, `$8` run).
const INSERT_MESSAGE: &str = "INSERT INTO agent_messages \
     (session_id, seq, author_kind, author_user_id, author_run_id, author_script, text, run_id, \
      delivered_at, answered_turn) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, \
             CASE WHEN $8::uuid IS NULL THEN NULL ELSE now() END, \
             CASE WHEN $8::uuid IS NULL THEN NULL ELSE 1 END) RETURNING id";

fn message_values(
    session: Uuid,
    seq: i32,
    author: &MessageAuthor,
    text: &str,
    run: Option<Uuid>,
) -> Vec<sea_orm::Value> {
    vec![
        session.into(),
        seq.into(),
        author.kind.into(),
        author.user_id.into(),
        author.run_id.into(),
        author.script.clone().into(),
        text.to_owned().into(),
        run.into(),
    ]
}

fn id_of(row: Option<QueryResult>, ctx: &'static str) -> Result<Uuid, StoreError> {
    row.ok_or(StoreError::NotFound)?
        .try_get("", "id")
        .map_err(db_err(ctx))
}

impl AgentSessionStore {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// The session of first run `run_id`, its opening message (delivered to that run as turn 1)
    /// and `runs.session_id`. Its CLI session is named after it (`--session-id`), so it can be
    /// resumed even when its first run never finished a turn.
    pub async fn create(&self, new: &NewSession) -> Result<(), StoreError> {
        let ctx = "agent_session::create";
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        txn.execute(stmt(
            "INSERT INTO agent_sessions (id, scope_kind, owner_id, agent_slug, definition_digest, \
               draft, started_by, started_by_script, current_run_id, phase, idle_timeout_ms, \
               workspace_ttl_ms, cli_session_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $1, 'starting', $9, $10, $1::text)",
            vec![
                new.id.into(),
                new.scope.kind().as_db().into(),
                new.scope.owner_id().into(),
                new.agent_slug.clone().into(),
                new.definition_digest.clone().into(),
                new.draft.into(),
                new.started_by.into(),
                new.started_by_script.clone().into(),
                (new.idle_timeout_ms as i64).into(),
                (new.workspace_ttl_ms as i64).into(),
            ],
        ))
        .await
        .map_err(db_err(ctx))?;
        txn.query_one(stmt(
            INSERT_MESSAGE,
            message_values(new.id, 0, &new.author, &new.prompt, Some(new.id)),
        ))
        .await
        .map_err(db_err(ctx))?;
        txn.execute(stmt(
            "UPDATE runs SET session_id = $1 WHERE id = $1",
            vec![new.id.into()],
        ))
        .await
        .map_err(db_err(ctx))?;
        txn.commit().await.map_err(db_err(ctx))
    }

    pub async fn get(&self, id: Uuid) -> Result<Option<AgentSession>, StoreError> {
        let ctx = "agent_session::get";
        let row = self
            .db
            .query_one(stmt(
                &format!("SELECT {SESSION_COLS} FROM agent_sessions WHERE id = $1"),
                vec![id.into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        row.map(|r| session(&r)).transpose()
    }

    /// The session run `run_id` belongs to.
    pub async fn of_run(&self, run_id: Uuid) -> Result<Option<AgentSession>, StoreError> {
        let ctx = "agent_session::of_run";
        let row = self
            .db
            .query_one(stmt(
                &format!(
                    "SELECT {SESSION_COLS} FROM agent_sessions \
                     WHERE id = (SELECT session_id FROM runs WHERE id = $1)"
                ),
                vec![run_id.into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        row.map(|r| session(&r)).transpose()
    }

    /// An agent's sessions in `scope`, newest first. The scope matters: a slug is unique only
    /// among existing objects, so a deleted agent's sessions must not show under a new agent of
    /// the same slug in another scope.
    pub async fn list(
        &self,
        agent: &str,
        scope: crate::model::Scope,
        limit: u64,
    ) -> Result<Vec<AgentSession>, StoreError> {
        let ctx = "agent_session::list";
        let rows = self
            .db
            .query_all(stmt(
                &format!(
                    "SELECT {SESSION_COLS} FROM agent_sessions WHERE agent_slug = $1 \
                       AND scope_kind = $2 AND owner_id IS NOT DISTINCT FROM $3 \
                     ORDER BY created_at DESC LIMIT $4"
                ),
                vec![
                    agent.to_owned().into(),
                    scope.kind().as_db().into(),
                    scope.owner_id().into(),
                    (limit as i64).into(),
                ],
            ))
            .await
            .map_err(db_err(ctx))?;
        rows.iter().map(session).collect()
    }

    pub async fn messages(&self, session_id: Uuid) -> Result<Vec<AgentMessage>, StoreError> {
        let ctx = "agent_session::messages";
        let rows = self
            .db
            .query_all(stmt(
                &format!(
                    "SELECT {} FROM agent_messages WHERE session_id = $1 ORDER BY seq",
                    super::agent_session_rows::MESSAGE_COLS
                ),
                vec![session_id.into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        rows.iter().map(message).collect()
    }

    /// The session's runs, oldest first.
    pub async fn runs(&self, session_id: Uuid) -> Result<Vec<Uuid>, StoreError> {
        let ctx = "agent_session::runs";
        let rows = self
            .db
            .query_all(stmt(
                "SELECT id FROM runs WHERE session_id = $1 ORDER BY created_at, id",
                vec![session_id.into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        rows.iter()
            .map(|r| r.try_get("", "id").map_err(db_err(ctx)))
            .collect()
    }

    /// Adds a message under the session's lock: queued for a live session (at most
    /// [`MAX_QUEUED_MESSAGES`] undelivered), or claiming an ended, resumable one for a
    /// continuation.
    pub async fn post(
        &self,
        session_id: Uuid,
        author: &MessageAuthor,
        text: &str,
    ) -> Result<Posted, StoreError> {
        let ctx = "agent_session::post";
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        let row = txn
            .query_one(stmt(
                "SELECT phase, ended_by, draft, resumable_until AS until, current_run_id, \
                        (resumable_until IS NOT NULL AND resumable_until > now()) AS resumable, \
                        (SELECT count(*) FROM agent_messages m \
                          WHERE m.session_id = s.id AND m.delivered_at IS NULL) AS queued, \
                        (SELECT COALESCE(max(seq), -1) + 1 FROM agent_messages m \
                          WHERE m.session_id = s.id) AS next_seq, \
                        EXISTS (SELECT 1 FROM runs r WHERE r.id = s.current_run_id \
                          AND r.status NOT IN ('queued', 'dispatched', 'running')) AS run_over \
                 FROM agent_sessions s WHERE id = $1 FOR UPDATE",
                vec![session_id.into()],
            ))
            .await
            .map_err(db_err(ctx))?
            .ok_or(StoreError::NotFound)?;
        let get = |c: &str| row.try_get::<Option<String>>("", c).map_err(db_err(ctx));
        let phase = get("phase")?.unwrap_or_default();
        let ended_by = get("ended_by")?;
        let resumable_until = row
            .try_get::<Option<chrono::DateTime<chrono::FixedOffset>>>("", "until")
            .map_err(db_err(ctx))?
            .map(|t| t.with_timezone(&chrono::Utc));
        let draft: bool = row.try_get("", "draft").map_err(db_err(ctx))?;
        let resumable: bool = row.try_get("", "resumable").map_err(db_err(ctx))?;
        let queued: i64 = row.try_get("", "queued").map_err(db_err(ctx))?;
        let seq: i32 = row.try_get("", "next_seq").map_err(db_err(ctx))?;
        let run_over: bool = row.try_get("", "run_over").map_err(db_err(ctx))?;
        let previous_run: Option<Uuid> = row.try_get("", "current_run_id").map_err(db_err(ctx))?;
        let ended = phase == "ended";
        // Its run is over but the session not settled yet: nothing would deliver a queued
        // message. Busy, so the sender retries once it settled (and continues it).
        if !ended && run_over {
            return Ok(Posted::Busy);
        }
        if ended && (draft || !resumable) {
            return Ok(Posted::NotResumable);
        }
        if !ended && queued >= MAX_QUEUED_MESSAGES {
            return Ok(Posted::Busy);
        }
        // The old run leaves `current_run_id` with the claim: it is terminal, and the settle
        // sweep would otherwise end the session again before the continuation's run attaches.
        if ended {
            txn.execute(stmt(
                "UPDATE agent_sessions SET phase = 'starting', ended_by = NULL, \
                   resumable_until = NULL, current_run_id = NULL, updated_at = now() \
                 WHERE id = $1",
                vec![session_id.into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        }
        let message = id_of(
            txn.query_one(stmt(
                INSERT_MESSAGE,
                message_values(session_id, seq, author, text, None),
            ))
            .await
            .map_err(db_err(ctx))?,
            ctx,
        )?;
        txn.commit().await.map_err(db_err(ctx))?;
        Ok(if ended {
            Posted::Continue {
                message,
                seq,
                ended_by,
                resumable_until,
                previous_run,
            }
        } else {
            Posted::Queued { message, seq }
        })
    }

    /// A continuation that did not start: the message goes and the session is ended again, with
    /// the window and run it had ([`Posted::Continue`], the locked row's) — the workspace's own
    /// expiry did not move, so a refusal must not stretch it.
    pub async fn undo_continue(
        &self,
        session_id: Uuid,
        message: Uuid,
        (ended_by, resumable_until): (Option<String>, Option<chrono::DateTime<chrono::Utc>>),
        previous_run: Option<Uuid>,
    ) -> Result<(), StoreError> {
        let ctx = "agent_session::undo_continue";
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        txn.execute(stmt(
            "DELETE FROM agent_messages WHERE id = $1 AND delivered_at IS NULL",
            vec![message.into()],
        ))
        .await
        .map_err(db_err(ctx))?;
        txn.execute(stmt(
            "UPDATE agent_sessions SET phase = 'ended', ended_by = $2, updated_at = now(), \
               resumable_until = $3, current_run_id = $4 \
             WHERE id = $1 AND phase = 'starting' AND current_run_id IS NULL",
            vec![
                session_id.into(),
                ended_by.into(),
                resumable_until.into(),
                previous_run.into(),
            ],
        ))
        .await
        .map_err(db_err(ctx))?;
        txn.commit().await.map_err(db_err(ctx))
    }

    /// A continuation's run joins the session.
    pub async fn attach_run(&self, session_id: Uuid, run_id: Uuid) -> Result<(), StoreError> {
        let ctx = "agent_session::attach_run";
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        txn.execute(stmt(
            "UPDATE runs SET session_id = $1 WHERE id = $2",
            vec![session_id.into(), run_id.into()],
        ))
        .await
        .map_err(db_err(ctx))?;
        txn.execute(stmt(
            "UPDATE agent_sessions SET current_run_id = $2, phase = 'starting', \
               idle_deadline_at = NULL, resumable_until = NULL, ended_by = NULL, \
               updated_at = now() WHERE id = $1",
            vec![session_id.into(), run_id.into()],
        ))
        .await
        .map_err(db_err(ctx))?;
        txn.commit().await.map_err(db_err(ctx))
    }

    /// The oldest message the session's process has not got yet.
    pub async fn next_pending(&self, session_id: Uuid) -> Result<Option<AgentMessage>, StoreError> {
        let ctx = "agent_session::next_pending";
        let row = self
            .db
            .query_one(stmt(
                &format!(
                    "SELECT {} FROM agent_messages WHERE session_id = $1 AND delivered_at IS NULL \
                     ORDER BY seq LIMIT 1",
                    super::agent_session_rows::MESSAGE_COLS
                ),
                vec![session_id.into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        row.map(|r| message(&r)).transpose()
    }

    /// `message` goes to run `run_id`: it opens the session's next turn (returned).
    pub async fn deliver(
        &self,
        session_id: Uuid,
        message: Uuid,
        run_id: Uuid,
    ) -> Result<i32, StoreError> {
        let ctx = "agent_session::deliver";
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        let turn = txn
            .query_one(stmt(
                "UPDATE agent_sessions SET phase = 'working', idle_deadline_at = NULL, \
                   updated_at = now() WHERE id = $1 RETURNING turns + 1 AS turn",
                vec![session_id.into()],
            ))
            .await
            .map_err(db_err(ctx))?
            .ok_or(StoreError::NotFound)?
            .try_get::<i32>("", "turn")
            .map_err(db_err(ctx))?;
        // A message whose turn never ended (Stop, a crash, a run's end) gives the number up,
        // or this turn's cost would be charged to its author too.
        txn.execute(stmt(
            "UPDATE agent_messages SET answered_turn = NULL \
             WHERE session_id = $1 AND answered_turn >= $2",
            vec![session_id.into(), turn.into()],
        ))
        .await
        .map_err(db_err(ctx))?;
        txn.execute(stmt(
            "UPDATE agent_messages SET delivered_at = now(), run_id = $2, answered_turn = $3 \
             WHERE id = $1",
            vec![message.into(), run_id.into(), turn.into()],
        ))
        .await
        .map_err(db_err(ctx))?;
        txn.commit().await.map_err(db_err(ctx))?;
        Ok(turn)
    }
}
