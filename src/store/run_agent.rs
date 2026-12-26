//! The agent half of [`RunStore`] (roadmap Fáze 7), raw SQL over the `runs` columns m0009 added:
//! the run token's hash (set at dispatch, resolved only while the run is `dispatched`/`running`,
//! cleared when it ends), the CLI's reported cost, and what the start-time limits count —
//! concurrent runs of an agent and the spend since midnight UTC (finished runs' `cost_usd`; the
//! caller reserves `max_budget_usd` for each one still going).

use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use uuid::Uuid;

use super::run::RunStore;
use super::{StoreError, db_err};

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// The agent run a run token belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunTokenRun {
    pub run_id: Uuid,
    /// `None`: a space agent.
    pub owner_id: Option<Uuid>,
    pub agent_slug: String,
    pub initiator_user_id: Option<Uuid>,
    /// The endpoints the run was planned with (`definition_snapshot.endpoints`) — not the live
    /// agent's: a draft run has no live row, and an edit mid-run must not change its reach.
    pub endpoints: Vec<String>,
    pub deadline_at: DateTime<Utc>,
}

/// What the limits count for one agent (or one initiator): runs still going and the cost of
/// today's finished ones.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AgentLoad {
    pub active: i64,
    pub spent_today: f64,
}

impl RunStore {
    /// The sessions over the same connection (a run's end settles its session, Fáze 8).
    pub fn sessions(&self) -> super::AgentSessionStore {
        super::AgentSessionStore::new(self.db.clone())
    }

    pub async fn set_run_token(&self, id: Uuid, hash: &str) -> Result<(), StoreError> {
        self.db
            .execute(stmt(
                "UPDATE runs SET run_token_hash = $2 WHERE id = $1",
                vec![id.into(), hash.into()],
            ))
            .await
            .map_err(db_err("run::set_run_token"))?;
        Ok(())
    }

    pub async fn resolve_run_token(&self, hash: &str) -> Result<Option<RunTokenRun>, StoreError> {
        let ctx = "run::resolve_run_token";
        let row = self
            .db
            .query_one(stmt(
                "SELECT id, owner_id, target_slug, initiator_user_id, deadline_at, \
                        definition_snapshot->'endpoints' AS endpoints FROM runs \
                 WHERE run_token_hash = $1 AND target_kind = 'agent' \
                   AND status IN ('dispatched', 'running')",
                vec![hash.into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        row.map(|r| {
            Ok(RunTokenRun {
                run_id: r.try_get("", "id").map_err(db_err(ctx))?,
                owner_id: r.try_get("", "owner_id").map_err(db_err(ctx))?,
                agent_slug: r.try_get("", "target_slug").map_err(db_err(ctx))?,
                initiator_user_id: r.try_get("", "initiator_user_id").map_err(db_err(ctx))?,
                endpoints: r
                    .try_get::<Option<serde_json::Value>>("", "endpoints")
                    .map_err(db_err(ctx))?
                    .and_then(|v| v.as_object().map(|o| o.keys().cloned().collect()))
                    .unwrap_or_default(),
                deadline_at: r
                    .try_get::<DateTime<chrono::FixedOffset>>("", "deadline_at")
                    .map_err(db_err(ctx))?
                    .with_timezone(&Utc),
            })
        })
        .transpose()
    }

    pub async fn set_cost(&self, id: Uuid, cost_usd: f64) -> Result<(), StoreError> {
        self.db
            .execute(stmt(
                "UPDATE runs SET cost_usd = $2 WHERE id = $1",
                vec![id.into(), cost_usd.into()],
            ))
            .await
            .map_err(db_err("run::set_cost"))?;
        Ok(())
    }

    pub async fn cost_of(&self, id: Uuid) -> Result<Option<f64>, StoreError> {
        let ctx = "run::cost_of";
        let row = self
            .db
            .query_one(stmt(
                "SELECT cost_usd::float8 AS c FROM runs WHERE id = $1",
                vec![id.into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        Ok(match row {
            Some(r) => r.try_get("", "c").map_err(db_err(ctx))?,
            None => None,
        })
    }

    /// The load of agent `slug` (`initiator`: what that user caused, any agent — the runs they
    /// started, but a session's spend by the author of each message, Fáze 8: their oneshot runs'
    /// cost plus their messages' turns today).
    pub async fn agent_load(
        &self,
        slug: Option<&str>,
        initiator: Option<Uuid>,
        exclude: Option<Uuid>,
    ) -> Result<AgentLoad, StoreError> {
        let ctx = "run::agent_load";
        let row = self
            .db
            .query_one(stmt(
                "SELECT count(*) FILTER (WHERE status IN ('queued', 'dispatched', 'running')) AS a, \
                        (COALESCE(SUM(cost_usd) FILTER (WHERE finished_at IS NOT NULL \
                           AND ($2::uuid IS NULL OR session_id IS NULL)), 0) \
                         + CASE WHEN $2::uuid IS NULL THEN 0 ELSE COALESCE((SELECT SUM(m.cost_usd) \
                             FROM agent_messages m WHERE m.author_user_id = $2 \
                               AND m.created_at >= date_trunc('day', now() AT TIME ZONE 'UTC') \
                                   AT TIME ZONE 'UTC'), 0) END)::float8 AS s \
                 FROM runs WHERE target_kind = 'agent' \
                   AND ($1::text IS NULL OR target_slug = $1) \
                   AND ($2::uuid IS NULL OR initiator_user_id = $2) \
                   AND ($3::uuid IS NULL OR id <> $3) \
                   AND (status IN ('queued', 'dispatched', 'running') \
                        OR created_at >= date_trunc('day', now() AT TIME ZONE 'UTC') AT TIME ZONE 'UTC')",
                vec![slug.map(str::to_owned).into(), initiator.into(), exclude.into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        Ok(match row {
            Some(r) => AgentLoad {
                active: r.try_get("", "a").map_err(db_err(ctx))?,
                spent_today: r.try_get("", "s").map_err(db_err(ctx))?,
            },
            None => AgentLoad::default(),
        })
    }
}
