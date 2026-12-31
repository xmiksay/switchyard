//! Claiming an idle-ended session for the message it still holds (Rozhodnutí 8, auto-continue):
//! a message the runner got just as the idle timeout closed stdin is queued again when the
//! session settles, and the server continues the session for it. The claim is the one
//! [`AgentSessionStore::post`] makes for a message into an ended session — `starting` under the
//! row's lock, old run and window kept — so a racing message and the auto-continuation start one
//! run between them, whichever locks the row first.

use sea_orm::{ConnectionTrait, TransactionTrait};
use uuid::Uuid;

use super::agent_session::AgentSessionStore;
use super::stmt;
use super::{StoreError, db_err};

/// Ends a claimed session again (`$1` session, `$2` the run it had when claimed), unless a run
/// attached meanwhile; its `ended_by` and window are still the row's.
pub(super) const RELEASE_CLAIM: &str = "UPDATE agent_sessions SET phase = 'ended', \
       updated_at = now() \
     WHERE id = $1 AND phase = 'starting' AND resumable_until IS NOT NULL \
       AND current_run_id IS NOT DISTINCT FROM $2";

impl AgentSessionStore {
    /// Claims the session for a continuation that `message` opens: only while it ended by its
    /// idle timeout, may still continue and `message` is its oldest undelivered one. `Some`: the
    /// run it had (for [`Self::release_claim`]); `None`: someone else continued it, or it
    /// cannot continue.
    pub async fn claim_queued(
        &self,
        session_id: Uuid,
        message: Uuid,
    ) -> Result<Option<Option<Uuid>>, StoreError> {
        let ctx = "agent_session::claim_queued";
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        let Some(row) = txn
            .query_one(stmt(
                "SELECT current_run_id, \
                        (SELECT m.id FROM agent_messages m \
                          WHERE m.session_id = s.id AND m.delivered_at IS NULL \
                          ORDER BY m.seq LIMIT 1) AS next \
                 FROM agent_sessions s WHERE id = $1 AND phase = 'ended' \
                   AND ended_by = 'idle' AND NOT draft \
                   AND resumable_until IS NOT NULL AND resumable_until > now() \
                 FOR UPDATE",
                vec![session_id.into()],
            ))
            .await
            .map_err(db_err(ctx))?
        else {
            return Ok(None);
        };
        let next: Option<Uuid> = row.try_get("", "next").map_err(db_err(ctx))?;
        if next != Some(message) {
            return Ok(None);
        }
        let previous: Option<Uuid> = row.try_get("", "current_run_id").map_err(db_err(ctx))?;
        txn.execute(stmt(
            "UPDATE agent_sessions SET phase = 'starting', updated_at = now() WHERE id = $1",
            vec![session_id.into()],
        ))
        .await
        .map_err(db_err(ctx))?;
        txn.commit().await.map_err(db_err(ctx))?;
        Ok(Some(previous))
    }

    /// A claimed continuation that did not start: ended again, its message kept queued.
    pub async fn release_claim(
        &self,
        session_id: Uuid,
        previous_run: Option<Uuid>,
    ) -> Result<(), StoreError> {
        self.db
            .execute(stmt(
                RELEASE_CLAIM,
                vec![session_id.into(), previous_run.into()],
            ))
            .await
            .map_err(db_err("agent_session::release_claim"))?;
        Ok(())
    }
}
