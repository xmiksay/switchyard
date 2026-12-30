//! What happens to runs outside their own task: a cancel request, the server's sweeps (a
//! restart interrupts what was running, a disabled initiator's runs are cancelled), and a parent
//! ending its unfinished children. Split from `run.rs` to keep it under the line cap.

use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect, Statement,
};
use uuid::Uuid;

use crate::entity::runs;
use crate::model::Slug;

use super::run::visibility_cond;
use super::run_codec::{state_to_str, str_to_channel};
use super::run_rows::summary_to_model;
use super::run_types::{RunChannel, RunState, RunSummary, RunVisibility};
use super::{RunStore, StoreError, db_err};

impl RunStore {
    /// Stamps `first_write_at` on `ids` that have none yet (Fáze 3, R3/T7).
    pub async fn mark_write(&self, ids: &[Uuid]) -> Result<(), StoreError> {
        use sea_orm::sea_query::Expr;
        runs::Entity::update_many()
            .col_expr(runs::Column::FirstWriteAt, Expr::current_timestamp().into())
            .filter(runs::Column::Id.is_in(ids.iter().copied()))
            .filter(runs::Column::FirstWriteAt.is_null())
            .exec(&self.db)
            .await
            .map_err(db_err("run::mark_write"))?;
        Ok(())
    }

    /// Marks a cancel request on the root of `id`'s tree — the unit a task runs — and returns
    /// that root, or `None` when no such run is visible or none of it is still running.
    pub async fn request_cancel(
        &self,
        visibility: &RunVisibility,
        id: Uuid,
    ) -> Result<Option<Uuid>, StoreError> {
        if runs::Entity::find_by_id(id)
            .filter(visibility_cond(visibility))
            .one(&self.db)
            .await
            .map_err(db_err("run::request_cancel"))?
            .is_none()
        {
            return Ok(None);
        }
        let root = self.root_of(id).await?;
        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE runs SET cancel_requested_at = COALESCE(cancel_requested_at, now()) \
                 WHERE id = $1 AND status IN ('queued', 'dispatched', 'running')",
                [root.into()],
            ))
            .await
            .map_err(db_err("run::request_cancel"))?;
        Ok((res.rows_affected() > 0).then_some(root))
    }

    /// The channel run `id` came in on; `None` when there is no such run (purged).
    pub async fn channel_of(&self, id: Uuid) -> Result<Option<RunChannel>, StoreError> {
        let channel: Option<String> = runs::Entity::find_by_id(id)
            .select_only()
            .column(runs::Column::Channel)
            .into_tuple()
            .one(&self.db)
            .await
            .map_err(db_err("run::channel_of"))?;
        channel.as_deref().map(str_to_channel).transpose()
    }

    /// The top of `id`'s run tree — the unit one task runs. An agent run is a root of its own
    /// (Fáze 7): `agent()` detaches it from the script that started it, so its cancel, its sweep
    /// and its live events are its own, never the script's.
    pub async fn root_of(&self, id: Uuid) -> Result<Uuid, StoreError> {
        let row = self
            .db
            .query_one(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "WITH RECURSIVE up(id, parent_run_id, is_root) AS ( \
                   SELECT id, parent_run_id, parent_run_id IS NULL OR target_kind = 'agent' \
                     FROM runs WHERE id = $1 \
                   UNION ALL SELECT r.id, r.parent_run_id, \
                     r.parent_run_id IS NULL OR r.target_kind = 'agent' FROM runs r \
                   JOIN up ON r.id = up.parent_run_id WHERE NOT up.is_root) \
                 SELECT id FROM up WHERE is_root",
                [id.into()],
            ))
            .await
            .map_err(db_err("run::root_of"))?;
        match row {
            Some(row) => row
                .try_get::<Uuid>("", "id")
                .map_err(db_err("run::root_of")),
            None => Ok(id),
        }
    }

    /// Open (queued, dispatched or running) root runs the server must stop — an agent run is a
    /// root of its own ([`Self::root_of`]): a cancel was requested (perhaps by another process),
    /// the initiating user was disabled (`user disable`, identity §7) or the initiating space
    /// token revoked.
    pub async fn cancel_candidates(&self) -> Result<Vec<Uuid>, StoreError> {
        let rows = self
            .db
            .query_all(Statement::from_string(
                DatabaseBackend::Postgres,
                "SELECT r.id FROM runs r \
                 LEFT JOIN users u ON u.id = r.initiator_user_id \
                 LEFT JOIN service_tokens t ON t.id = r.initiator_token_id \
                 WHERE r.status IN ('queued', 'dispatched', 'running') \
                   AND (r.parent_run_id IS NULL OR r.target_kind = 'agent') \
                   AND (r.cancel_requested_at IS NOT NULL OR u.disabled_at IS NOT NULL \
                        OR t.revoked_at IS NOT NULL)",
            ))
            .await
            .map_err(db_err("run::cancel_candidates"))?;
        rows.iter()
            .map(|r| {
                r.try_get::<Uuid>("", "id")
                    .map_err(db_err("run::cancel_candidates"))
            })
            .collect()
    }

    /// A queued or dispatched run's process starts (Fáze 4, Fáze 6): `running`, with the deadline
    /// its process now has. A run no longer waiting (cancelled meanwhile) is left as it is.
    pub async fn begin_running(
        &self,
        id: Uuid,
        deadline_at: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), StoreError> {
        self.db
            .execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE runs SET status = 'running', deadline_at = $2 \
                 WHERE id = $1 AND status IN ('queued', 'dispatched')",
                [id.into(), deadline_at.into()],
            ))
            .await
            .map_err(db_err("run::begin_running"))?;
        Ok(())
    }

    /// At server start nothing is running any more: every run left open by the previous process
    /// ends `interrupted` (one replica, roadmap §1) — a runner's too (Rozhodnutí 6/O2): its lease
    /// is unknown to the new process, so the runner is told to `cancel` it.
    pub async fn interrupt_running(&self) -> Result<u64, StoreError> {
        let res = self
            .db
            .execute(Statement::from_string(
                DatabaseBackend::Postgres,
                "UPDATE runs SET status = 'interrupted', finished_at = now() \
                 WHERE status IN ('queued', 'dispatched', 'running')",
            ))
            .await
            .map_err(db_err("run::interrupt_running"))?;
        Ok(res.rows_affected())
    }

    /// Ends every still-running descendant of `id` with `status` — a parent stopped by its
    /// watchdog or a cancel drops its children's futures mid-way.
    pub async fn finish_descendants(&self, id: Uuid, status: RunState) -> Result<(), StoreError> {
        self.db
            .execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                // An agent run is detached (Fáze 7): it and its subtree outlive whoever started it.
                "WITH RECURSIVE down(id) AS ( \
                   SELECT id FROM runs WHERE parent_run_id = $1 AND target_kind <> 'agent' \
                   UNION ALL SELECT r.id FROM runs r JOIN down ON r.parent_run_id = down.id \
                     WHERE r.target_kind <> 'agent') \
                 UPDATE runs SET status = $2, finished_at = now() \
                 WHERE id IN (SELECT id FROM down) AND status IN ('queued', 'dispatched', 'running')",
                [id.into(), state_to_str(status).into()],
            ))
            .await
            .map_err(db_err("run::finish_descendants"))?;
        Ok(())
    }

    /// The latest `limit` runs through `endpoint_slug` the caller may see, newest first.
    pub async fn list_for_endpoint(
        &self,
        visibility: &RunVisibility,
        endpoint_slug: &Slug,
        limit: u64,
    ) -> Result<Vec<RunSummary>, StoreError> {
        let rows = runs::Entity::find()
            .filter(visibility_cond(visibility))
            .filter(runs::Column::EndpointSlug.eq(endpoint_slug.as_str()))
            .order_by_desc(runs::Column::CreatedAt)
            .limit(limit)
            .into_partial_model()
            .all(&self.db)
            .await
            .map_err(db_err("run::list_for_endpoint"))?;
        rows.into_iter().map(summary_to_model).collect()
    }

    /// The direct children of `id` the caller may see, oldest first.
    pub async fn children(
        &self,
        visibility: &RunVisibility,
        id: Uuid,
    ) -> Result<Vec<RunSummary>, StoreError> {
        let rows = runs::Entity::find()
            .filter(visibility_cond(visibility))
            .filter(runs::Column::ParentRunId.eq(id))
            .order_by_asc(runs::Column::CreatedAt)
            .into_partial_model()
            .all(&self.db)
            .await
            .map_err(db_err("run::children"))?;
        rows.into_iter().map(summary_to_model).collect()
    }
}
