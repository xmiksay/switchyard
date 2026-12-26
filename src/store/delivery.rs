//! `hook_deliveries` façade: the dispatcher's queue in the database (R3/T12) — a restart loses
//! nothing, and `max_concurrent` is an ordinary query. A delivery is inserted before the intake
//! answers `202` ([`DeliveryStore::insert`], the dedupe), claimed one at a time
//! ([`DeliveryStore::claim_next`], `FOR UPDATE SKIP LOCKED`, never past the hook's
//! `max_concurrent`), and settled once its run ended.

use chrono::{DateTime, Utc};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection, EntityTrait, PaginatorTrait,
    QueryFilter, QueryOrder, QueryResult, QuerySelect, Statement,
};
use serde_json::Value;
use uuid::Uuid;

use crate::entity::hook_deliveries;

use super::{StoreError, db_err};

/// `hook_deliveries.status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryStatus {
    Pending,
    Running,
    Succeeded,
    Failed,
    Refused,
}

impl DeliveryStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            DeliveryStatus::Pending => "pending",
            DeliveryStatus::Running => "running",
            DeliveryStatus::Succeeded => "succeeded",
            DeliveryStatus::Failed => "failed",
            DeliveryStatus::Refused => "refused",
        }
    }
}

/// A delivery as accepted.
#[derive(Debug, Clone)]
pub struct NewDelivery {
    pub hook_id: Uuid,
    pub delivery_id: String,
    pub event_type: Option<String>,
    pub headers: Value,
    pub body: Value,
    /// `trigger::delivery::body_fingerprint`: deduped on besides `delivery_id` when set.
    pub body_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeliveryRecord {
    pub id: Uuid,
    pub hook_id: Uuid,
    pub delivery_id: String,
    pub event_type: Option<String>,
    pub received_at: DateTime<Utc>,
    pub headers: Value,
    pub body: Value,
    pub status: String,
    pub attempts: u32,
    pub next_attempt_at: Option<DateTime<Utc>>,
    pub run_id: Option<Uuid>,
    pub error: Option<String>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Clone)]
pub struct DeliveryStore {
    pub(super) db: DatabaseConnection,
}

impl DeliveryStore {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Accepts a delivery, due at once. `None`: the hook already has this delivery id or, when
    /// `body_sha256` is set, this body (dedupe — either unique key, so concurrent intakes of one
    /// delivery insert it once).
    pub async fn insert(&self, new: &NewDelivery) -> Result<Option<Uuid>, StoreError> {
        let row = self
            .db
            .query_one(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "INSERT INTO hook_deliveries \
                 (hook_id, delivery_id, event_type, headers, body, body_sha256, next_attempt_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, now()) \
                 ON CONFLICT DO NOTHING RETURNING id",
                [
                    new.hook_id.into(),
                    new.delivery_id.clone().into(),
                    new.event_type.clone().into(),
                    new.headers.clone().into(),
                    new.body.clone().into(),
                    new.body_sha256.clone().into(),
                ],
            ))
            .await
            .map_err(db_err("delivery::insert"))?;
        row.map(|r| r.try_get::<Uuid>("", "id"))
            .transpose()
            .map_err(db_err("delivery::insert"))
    }

    /// Whether the hook already has delivery `delivery_id` — or, when `body_sha256` is set, a
    /// delivery with that body, or had one before retention purged it (`hook_seen_bodies`) —
    /// whatever its status.
    pub async fn exists(
        &self,
        hook_id: Uuid,
        delivery_id: &str,
        body_sha256: Option<&str>,
    ) -> Result<bool, StoreError> {
        let row = self
            .db
            .query_one(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT EXISTS (SELECT 1 FROM hook_deliveries WHERE hook_id = $1 \
                     AND (delivery_id = $2 OR body_sha256 = $3)) \
                 OR EXISTS (SELECT 1 FROM hook_seen_bodies WHERE hook_id = $1 \
                     AND body_sha256 = $3) AS seen",
                [
                    hook_id.into(),
                    delivery_id.into(),
                    body_sha256.map(str::to_owned).into(),
                ],
            ))
            .await
            .map_err(db_err("delivery::exists"))?;
        row.map(|r| r.try_get::<bool>("", "seen"))
            .transpose()
            .map(|seen| seen.unwrap_or(false))
            .map_err(db_err("delivery::exists"))
    }

    /// How many of the hook's deliveries wait for a run.
    pub async fn pending_count(&self, hook_id: Uuid) -> Result<u64, StoreError> {
        let n = hook_deliveries::Entity::find()
            .filter(hook_deliveries::Column::HookId.eq(hook_id))
            .filter(hook_deliveries::Column::Status.eq("pending"))
            .count(&self.db)
            .await
            .map_err(db_err("delivery::pending_count"))?;
        Ok(n)
    }

    /// Takes the next due delivery of an enabled hook below its `max_concurrent`: `running`,
    /// one more attempt. `None` when nothing is due.
    pub async fn claim_next(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Option<DeliveryRecord>, StoreError> {
        let row = self
            .db
            .query_one(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE hook_deliveries SET status = 'running', attempts = attempts + 1, \
                   next_attempt_at = NULL \
                 WHERE id = ( \
                   SELECT d.id FROM hook_deliveries d JOIN hooks h ON h.id = d.hook_id \
                   WHERE d.status = 'pending' AND d.next_attempt_at <= $1 AND h.enabled \
                     AND (SELECT count(*) FROM hook_deliveries r \
                          WHERE r.hook_id = d.hook_id AND r.status = 'running') < h.max_concurrent \
                   ORDER BY d.next_attempt_at LIMIT 1 FOR UPDATE OF d SKIP LOCKED) \
                 RETURNING *",
                [now.into()],
            ))
            .await
            .map_err(db_err("delivery::claim_next"))?;
        row.map(|r| from_row(&r)).transpose()
    }

    /// Links a running delivery to the run serving it.
    pub async fn set_run(&self, id: Uuid, run_id: Uuid) -> Result<(), StoreError> {
        self.exec(
            "UPDATE hook_deliveries SET run_id = $2 WHERE id = $1",
            vec![id.into(), run_id.into()],
            "delivery::set_run",
        )
        .await
    }

    /// Ends a delivery: `succeeded`, `failed` or `refused`.
    pub async fn finish(
        &self,
        id: Uuid,
        status: DeliveryStatus,
        error: Option<&str>,
    ) -> Result<(), StoreError> {
        self.exec(
            "UPDATE hook_deliveries SET status = $2, error = $3, finished_at = now(), \
             next_attempt_at = NULL WHERE id = $1",
            vec![
                id.into(),
                status.as_str().into(),
                error.map(str::to_owned).into(),
            ],
            "delivery::finish",
        )
        .await
    }

    /// Puts a delivery back in the queue, due at `at` (a retry).
    pub async fn retry_at(
        &self,
        id: Uuid,
        at: DateTime<Utc>,
        error: Option<&str>,
    ) -> Result<(), StoreError> {
        self.exec(
            "UPDATE hook_deliveries SET status = 'pending', next_attempt_at = $2, error = $3 \
             WHERE id = $1",
            vec![id.into(), at.into(), error.map(str::to_owned).into()],
            "delivery::retry_at",
        )
        .await
    }

    /// Redelivery: a finished delivery is queued again with a fresh attempt count. `false` when
    /// it is still pending or running.
    pub async fn redeliver(&self, hook_id: Uuid, id: Uuid) -> Result<bool, StoreError> {
        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE hook_deliveries SET status = 'pending', attempts = 0, \
                 next_attempt_at = now(), error = NULL, finished_at = NULL \
                 WHERE id = $1 AND hook_id = $2 AND status IN ('succeeded', 'failed', 'refused')",
                [id.into(), hook_id.into()],
            ))
            .await
            .map_err(db_err("delivery::redeliver"))?;
        Ok(res.rows_affected() > 0)
    }

    /// At start, after the leftover runs were interrupted: a delivery left `running` goes back to
    /// the queue if none of its runs wrote and it has attempts left, else it failed (R3/T7). Its runs
    /// are found by `runs.trigger_event_id`, stored with the run row before any dispatch — not by
    /// `run_id`, which is linked only after the run already started and may be missing after a
    /// crash.
    pub async fn recover(&self) -> Result<u64, StoreError> {
        let res = self
            .db
            .execute(Statement::from_string(
                DatabaseBackend::Postgres,
                "UPDATE hook_deliveries d SET \
                   status = CASE WHEN r.again THEN 'pending' ELSE 'failed' END, \
                   next_attempt_at = CASE WHEN r.again THEN now() END, \
                   finished_at = CASE WHEN r.again THEN NULL ELSE now() END, \
                   error = 'interrupted by a server restart' \
                 FROM (SELECT x.id, \
                         NOT EXISTS (SELECT 1 FROM runs \
                           WHERE trigger_event_id = x.id AND channel = 'hook' \
                             AND first_write_at IS NOT NULL) \
                           AND x.attempts < h.max_attempts AS again \
                       FROM hook_deliveries x JOIN hooks h ON h.id = x.hook_id \
                       WHERE x.status = 'running') r \
                 WHERE d.id = r.id",
            ))
            .await
            .map_err(db_err("delivery::recover"))?;
        Ok(res.rows_affected())
    }

    pub async fn get(&self, hook_id: Uuid, id: Uuid) -> Result<Option<DeliveryRecord>, StoreError> {
        let row = hook_deliveries::Entity::find_by_id(id)
            .filter(hook_deliveries::Column::HookId.eq(hook_id))
            .one(&self.db)
            .await
            .map_err(db_err("delivery::get"))?;
        Ok(row.map(to_model))
    }

    /// A hook's deliveries, newest first.
    pub async fn list(&self, hook_id: Uuid, limit: u64) -> Result<Vec<DeliveryRecord>, StoreError> {
        let rows = hook_deliveries::Entity::find()
            .filter(hook_deliveries::Column::HookId.eq(hook_id))
            .order_by_desc(hook_deliveries::Column::ReceivedAt)
            .limit(limit)
            .all(&self.db)
            .await
            .map_err(db_err("delivery::list"))?;
        Ok(rows.into_iter().map(to_model).collect())
    }

    /// Deletes finished deliveries received before `before`, keeping each one's body
    /// fingerprint in `hook_seen_bodies` (in the same statement), so the body-dedupe outlives it.
    pub async fn purge(&self, before: DateTime<Utc>) -> Result<u64, StoreError> {
        let row = self
            .db
            .query_one(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "WITH gone AS (
                     DELETE FROM hook_deliveries
                     WHERE received_at < $1 AND status IN ('succeeded', 'failed', 'refused')
                     RETURNING hook_id, body_sha256, received_at
                 ), kept AS (
                     INSERT INTO hook_seen_bodies (hook_id, body_sha256, first_seen)
                     SELECT hook_id, body_sha256, min(received_at)::date FROM gone
                     WHERE body_sha256 IS NOT NULL GROUP BY 1, 2
                     ON CONFLICT DO NOTHING
                 )
                 SELECT count(*) AS n FROM gone",
                [before.into()],
            ))
            .await
            .map_err(db_err("delivery::purge"))?;
        let n = row
            .map(|r| r.try_get::<i64>("", "n"))
            .transpose()
            .map_err(db_err("delivery::purge"))?;
        Ok(n.unwrap_or(0).max(0) as u64)
    }

    async fn exec(
        &self,
        sql: &str,
        values: Vec<sea_orm::Value>,
        context: &'static str,
    ) -> Result<(), StoreError> {
        self.db
            .execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                sql,
                values,
            ))
            .await
            .map_err(db_err(context))?;
        Ok(())
    }
}

fn from_row(r: &QueryResult) -> Result<DeliveryRecord, StoreError> {
    use sea_orm::FromQueryResult;
    let model =
        hook_deliveries::Model::from_query_result(r, "").map_err(db_err("delivery::from_row"))?;
    Ok(to_model(model))
}

fn to_model(row: hook_deliveries::Model) -> DeliveryRecord {
    DeliveryRecord {
        id: row.id,
        hook_id: row.hook_id,
        delivery_id: row.delivery_id,
        event_type: row.event_type,
        received_at: row.received_at.into(),
        headers: row.headers,
        body: row.body,
        status: row.status,
        attempts: u32::try_from(row.attempts).unwrap_or(0),
        next_attempt_at: row.next_attempt_at.map(Into::into),
        run_id: row.run_id,
        error: row.error,
        finished_at: row.finished_at.map(Into::into),
    }
}
