//! `runs`/`run_calls` façade — the audit trail. Not a "definition": writing a run never
//! bumps `meta.definitions_generation`. There is no `model::Run` (the audit trail isn't one
//! of the tool-definition aggregates `model` describes), so this store defines its own
//! plain, scalar-only request/response types, same reasoning as `store::user`.

use chrono::{DateTime, Duration, Utc};
use sea_orm::sea_query::{Alias, Expr, Func, SimpleExpr};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    EntityTrait, QueryFilter, QueryOrder, QuerySelect, Select, Set, Statement, TransactionTrait,
};
use serde_json::Value;
use uuid::Uuid;

use crate::entity::{run_calls, runs};
use crate::model::Slug;

use super::run_codec::{
    caller_kind_to_str, channel_to_str, outcome_to_str, state_to_str, target_kind_to_str,
};
use super::run_rows::{call_to_model, detail_to_model, insert_call, summary_to_model};
use super::{StoreError, db_err, in_scope};

pub use super::run_types::{
    NewRun, NewRunCall, RunCall, RunCaller, RunCallerKind, RunChannel, RunDetail, RunFilter,
    RunFinish, RunOutcome, RunState, RunSummary, RunTargetKind, RunVisibility,
};

#[derive(Clone)]
pub struct RunStore {
    pub(super) db: DatabaseConnection,
}

impl RunStore {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Writes a run as it starts (`running`, roadmap 2d R2d/T2): a parent must exist before its
    /// children, a `202` needs an id, and a cancel needs a row to mark.
    pub async fn start(&self, run: &NewRun) -> Result<Uuid, StoreError> {
        let id = Uuid::new_v4();
        let lineage: Vec<Value> = run
            .review_lineage
            .iter()
            .map(|s| Value::String(s.as_str().to_owned()))
            .collect();
        runs::ActiveModel {
            id: Set(id),
            scope_kind: Set(run.scope.kind().as_db().to_owned()),
            owner_id: Set(run.scope.owner_id()),
            initiator_user_id: Set(run.initiator_user_id),
            initiator_token_id: Set(run.initiator_token_id),
            endpoint_slug: Set(run.endpoint_slug.as_ref().map(|s| s.as_str().to_owned())),
            tool_name: Set(run.tool_name.clone()),
            target_kind: Set(target_kind_to_str(run.target_kind).to_owned()),
            target_slug: Set(run.target_slug.as_str().to_owned()),
            caller_kind: Set(caller_kind_to_str(run.caller_kind).to_owned()),
            caller_id: Set(run.caller_id.clone()),
            delegation: Set(run.delegation.clone()),
            delegation_subject: Set(run.delegation_subject.clone()),
            request_id: Set(run.request_id.clone()),
            execution_start: Set(run.execution_start.into()),
            definition_snapshot: Set(run.definition_snapshot.clone()),
            definition_digest: Set(run.definition_digest.clone()),
            input_redacted: Set(run.input_redacted.clone()),
            output_redacted: Set(None),
            status: Set(state_to_str(if run.queued {
                RunState::Queued
            } else {
                RunState::Running
            })
            .to_owned()),
            outcome: Set(None),
            parent_run_id: Set(run.parent_run_id),
            channel: Set(channel_to_str(run.channel).to_owned()),
            review_lineage: Set(Value::Array(lineage)),
            deadline_at: Set(run.deadline_at.into()),
            cancel_requested_at: Set(None),
            finished_at: Set(None),
            errors: Set(None),
            calls_made: Set(0),
            bytes_in: Set(0),
            pages_fetched: Set(0),
            budget_snapshot: Set(None),
            timings: Set(None),
            draft: Set(run.draft),
            versions: Set(run.versions.clone()),
            state_layer: Set(run.state_layer),
            trigger_event_id: Set(run.trigger_event_id),
            first_write_at: Set(None),
            ..Default::default()
        }
        .insert(&self.db)
        .await
        .map_err(db_err("run::start"))?;
        // `agent.<slug>.read` reads an agent run and everything under it (Fáze 7); a personal
        // agent's owner too, even a child run in the space (a space endpoint it called).
        if run.agent_slug.is_some() || run.parent_run_id.is_some() {
            self.db
                .execute(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "UPDATE runs SET \
                        agent_slug = COALESCE($2, (SELECT p.agent_slug FROM runs p WHERE p.id = $3)), \
                        agent_owner_id = CASE WHEN $2::text IS NOT NULL THEN $4::uuid \
                            ELSE (SELECT p.agent_owner_id FROM runs p WHERE p.id = $3) END \
                     WHERE id = $1",
                    [
                        id.into(),
                        run.agent_slug.clone().into(),
                        run.parent_run_id.into(),
                        run.scope.owner_id().into(),
                    ],
                ))
                .await
                .map_err(db_err("run::start"))?;
        }
        Ok(id)
    }

    /// Ends a running run: its terminal state, outcome, output and counters, and one `run_calls`
    /// row per attempted request — in one transaction. A run already terminal (the startup sweep
    /// marked it `interrupted`) keeps that state; its calls are still recorded.
    pub async fn finish(
        &self,
        id: Uuid,
        finish: &RunFinish,
        calls: &[NewRunCall],
    ) -> Result<(), StoreError> {
        let txn = self.db.begin().await.map_err(db_err("run::finish"))?;
        let outcome = finish.outcome.map(outcome_to_str);
        txn.execute(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE runs SET status = $2, outcome = $3, output_redacted = $4, errors = $5, \
             calls_made = $6, bytes_in = $7, pages_fetched = $8, budget_snapshot = $9, \
             timings = $10, exec = $11, finished_at = now(), run_token_hash = NULL \
             WHERE id = $1 AND status IN ('queued', 'dispatched', 'running')",
            [
                id.into(),
                state_to_str(finish.status).into(),
                outcome.map(str::to_owned).into(),
                finish.output_redacted.clone().into(),
                finish.errors.clone().into(),
                (finish.calls_made as i32).into(),
                (finish.bytes_in as i64).into(),
                (finish.pages_fetched as i32).into(),
                finish.budget_snapshot.clone().into(),
                finish.timings.clone().into(),
                finish.exec.clone().into(),
            ],
        ))
        .await
        .map_err(db_err("run::finish"))?;
        for call in calls {
            insert_call(&txn, id, call).await?;
        }
        txn.commit().await.map_err(db_err("run::finish"))
    }

    /// A run that starts and finishes at once (the CLI's own dispatch).
    pub async fn create(
        &self,
        run: &NewRun,
        finish: &RunFinish,
        calls: &[NewRunCall],
    ) -> Result<Uuid, StoreError> {
        let id = self.start(run).await?;
        self.finish(id, finish, calls).await?;
        Ok(id)
    }

    /// `server::api`'s `GET /api/runs/{id}` — the one route allowed to carry `definition_snapshot`
    /// and every other column [`RunSummary`] leaves off (see [`RunDetail`]'s own doc). A run
    /// `visibility` does not cover comes back `None`, indistinguishable from a nonexistent id.
    pub async fn get(
        &self,
        visibility: &RunVisibility,
        id: Uuid,
    ) -> Result<Option<(RunDetail, Vec<RunCall>)>, StoreError> {
        let Some(row) = runs::Entity::find_by_id(id)
            .filter(visibility_cond(visibility))
            .one(&self.db)
            .await
            .map_err(db_err("run::get"))?
        else {
            return Ok(None);
        };
        let call_rows = run_calls::Entity::find()
            .filter(run_calls::Column::RunId.eq(id))
            .order_by_asc(run_calls::Column::Seq)
            .all(&self.db)
            .await
            .map_err(db_err("run::get"))?;
        let calls = call_rows
            .into_iter()
            .map(call_to_model)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some((detail_to_model(row)?, calls)))
    }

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
            .all(&self.db)
            .await
            .map_err(db_err("run::list_for_endpoint"))?;
        rows.into_iter().map(summary_to_model).collect()
    }

    /// `server::api`'s `GET /api/runs`: an optional endpoint/status filter plus offset paging —
    /// [`Self::list_for_endpoint`] alone can't express either, and neither is a rule this crate's
    /// admin UI can do without once the run log has more than a page's worth of history.
    pub async fn list(
        &self,
        visibility: &RunVisibility,
        filter: &RunFilter,
    ) -> Result<Vec<RunSummary>, StoreError> {
        let mut query: Select<runs::Entity> =
            runs::Entity::find().filter(visibility_cond(visibility));
        if let Some(scope) = filter.scope {
            query = query.filter(in_scope(runs::Column::OwnerId, scope));
        }
        if let Some(slug) = &filter.endpoint_slug {
            query = query.filter(runs::Column::EndpointSlug.eq(slug.as_str()));
        }
        if let Some(status) = filter.status {
            query = query.filter(runs::Column::Status.eq(state_to_str(status)));
        }
        if let Some(outcome) = filter.outcome {
            query = query.filter(runs::Column::Outcome.eq(outcome_to_str(outcome)));
        }
        let rows = query
            .order_by_desc(runs::Column::CreatedAt)
            .limit(filter.limit)
            .offset(filter.offset)
            .all(&self.db)
            .await
            .map_err(db_err("run::list"))?;
        rows.into_iter().map(summary_to_model).collect()
    }

    /// Deletes `runs` older than `retention_days`, in batches of at most `batch_size` rows,
    /// looping until a pass deletes fewer than `batch_size` — so a first sweep on a long-lived
    /// instance (potentially millions of eligible rows) never holds one long-running
    /// transaction open and stalls live traffic. `run_calls` needs no separate delete: its FK
    /// (`migration::m0003_runs_state`) is `ON DELETE CASCADE`.
    ///
    /// Raw SQL, not `delete_many()`: `sea_orm`'s query builder has no `LIMIT` on `DELETE`, so a
    /// bounded batch has to be expressed as a subquery — same reasoning as `db::
    /// run_migrations_locked`'s advisory lock being raw SQL too.
    pub async fn purge_expired(
        &self,
        retention_days: u32,
        batch_size: u64,
    ) -> Result<u64, StoreError> {
        // `batch_size == 0` can't make progress (every pass would delete 0 rows, which is also
        // the loop's "done" signal) — bail rather than spin forever. Only reachable if a future
        // caller passes a bad constant; production always calls this with a fixed, non-zero one.
        let (Some(cutoff), false) = (cutoff_for(retention_days), batch_size == 0) else {
            return Ok(0);
        };
        let mut total = 0u64;
        loop {
            let res = self
                .db
                .execute(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    // Only terminal runs: a live run is never swept from under its task. A child
                    // goes with its parent (`ON DELETE CASCADE`).
                    "DELETE FROM runs WHERE id IN \
                     (SELECT id FROM runs WHERE created_at < $1 \
                      AND status NOT IN ('queued', 'dispatched', 'running') LIMIT $2)",
                    [cutoff.into(), (batch_size as i64).into()],
                ))
                .await
                .map_err(db_err("run::purge_expired"))?;
            let deleted = res.rows_affected();
            total += deleted;
            if deleted < batch_size {
                break;
            }
        }
        Ok(total)
    }
}

/// The SQL twin of `authz::can_read_run`: the initiator, the owner of a personal run, the holder
/// of `endpoint.<slug>.review` for a space run made through that endpoint or under an ancestor
/// run through one (R2d/O3), and a space token for the runs it started.
pub(super) fn visibility_cond(visibility: &RunVisibility) -> Condition {
    match visibility {
        RunVisibility::All => Condition::all(),
        RunVisibility::Token(token_id) => {
            Condition::all().add(runs::Column::InitiatorTokenId.eq(*token_id))
        }
        RunVisibility::For {
            user_id,
            review_slugs,
            endpoints,
            trigger_reviews,
            agent_reads,
            agent_writes,
        } => {
            // Fáze 7: starting an agent does not let one read its run — `read` always does.
            let not_agent = Expr::cust("runs.agent_slug IS NULL");
            let mut any = Condition::any()
                .add(runs::Column::OwnerId.eq(*user_id))
                .add(
                    Condition::all()
                        .add(runs::Column::InitiatorUserId.eq(*user_id))
                        .add(not_agent),
                )
                // Fáze 12: a oneshot agent test is its tester's — `agent.test` may answer
                // `pending`, and `run.get` then reads the result.
                .add(
                    Condition::all()
                        .add(runs::Column::InitiatorUserId.eq(*user_id))
                        .add(runs::Column::Channel.eq(channel_to_str(RunChannel::Test)))
                        .add(Expr::cust("runs.session_id IS NULL")),
                );
            // A personal agent's tree is its owner's; a claim never reaches a personal agent.
            any = any.add(Expr::cust_with_values(
                "runs.agent_owner_id = $1",
                [*user_id],
            ));
            if !agent_reads.is_empty() {
                any = any.add(Expr::cust_with_values(
                    "(runs.agent_slug = ANY($1) AND runs.agent_owner_id IS NULL)",
                    [agent_reads.clone()],
                ));
            }
            if !agent_writes.is_empty() {
                any = any.add(Expr::cust_with_values(
                    "(runs.agent_slug = ANY($1) AND runs.agent_owner_id IS NULL \
                      AND runs.session_id IS NOT NULL)",
                    [agent_writes.clone()],
                ));
            }
            if !review_slugs.is_empty() {
                any = any.add(
                    Condition::all()
                        .add(runs::Column::OwnerId.is_null())
                        .add(through_any(review_slugs)),
                );
            }
            // A space trigger's run tree (no person initiated it) for its reviewers; children
            // carry the trigger as their caller too, so its log flows to them as well.
            for (kind, slug) in trigger_reviews {
                any = any.add(
                    Condition::all()
                        .add(runs::Column::OwnerId.is_null())
                        .add(runs::Column::InitiatorUserId.is_null())
                        .add(runs::Column::CallerKind.eq(kind.as_str()))
                        .add(runs::Column::CallerId.eq(slug.as_str())),
                );
            }
            match endpoints {
                Some(endpoints) => Condition::all().add(any).add(through_any(endpoints)),
                None => any,
            }
        }
    }
}

/// A run through one of `slugs`, or under an ancestor run through one (R2d/O3). Empty matches nothing.
fn through_any(slugs: &[String]) -> Condition {
    let mut through = Condition::any().add(runs::Column::EndpointSlug.is_in(slugs.iter().cloned()));
    for slug in slugs {
        // `jsonb_exists` is the `?` operator, which a placeholder scheme would misread.
        let exists = Func::cust(Alias::new("jsonb_exists"))
            .arg(Expr::col((runs::Entity, runs::Column::ReviewLineage)))
            .arg(slug.clone());
        through = through.add(SimpleExpr::FunctionCall(exists));
    }
    through
}

/// `retention_days == 0` means "keep forever", not "delete everything" — a config typo (or an
/// env var that fails to parse and silently lands on a zero default some other way) must never
/// be read as "purge every run immediately". `None` here is what makes [`RunStore::purge_expired`]
/// short-circuit before issuing a single `DELETE`.
fn cutoff_for(retention_days: u32) -> Option<DateTime<Utc>> {
    if retention_days == 0 {
        None
    } else {
        Some(Utc::now() - Duration::days(retention_days.into()))
    }
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
