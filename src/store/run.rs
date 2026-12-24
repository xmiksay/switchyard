//! `runs`/`run_calls` façade — the audit trail. Not a "definition": writing a run never
//! bumps `meta.definitions_generation`. There is no `model::Run` (the audit trail isn't one
//! of the tool-definition aggregates `model` describes), so this store defines its own
//! plain, scalar-only request/response types, same reasoning as `store::user`.

use chrono::{DateTime, Duration, Utc};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    EntityTrait, QueryFilter, QueryOrder, QuerySelect, Select, Set, Statement, TransactionTrait,
};
use uuid::Uuid;

use crate::entity::{run_calls, runs};
use crate::model::{Scope, Slug};

use super::run_types::{
    caller_kind_to_str, status_to_str, str_to_caller_kind, str_to_status, str_to_target_kind,
    target_kind_to_str,
};
use super::{StoreError, db_err, in_scope, parse_slug};

pub use super::run_types::{
    NewRun, NewRunCall, RunCall, RunCaller, RunCallerKind, RunDetail, RunFilter, RunStatus,
    RunSummary, RunTargetKind, RunVisibility,
};

#[derive(Clone)]
pub struct RunStore {
    db: DatabaseConnection,
}

impl RunStore {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    pub async fn create(&self, run: &NewRun, calls: &[NewRunCall]) -> Result<Uuid, StoreError> {
        let id = Uuid::new_v4();
        let txn = self.db.begin().await.map_err(db_err("run::create"))?;
        runs::ActiveModel {
            id: Set(id),
            scope_kind: Set(run.scope.kind().as_db().to_owned()),
            owner_id: Set(run.scope.owner_id()),
            initiator_user_id: Set(run.initiator_user_id),
            endpoint_slug: Set(run.endpoint_slug.as_str().to_owned()),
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
            output_redacted: Set(run.output_redacted.clone()),
            status: Set(status_to_str(run.status).to_owned()),
            errors: Set(run.errors.clone()),
            calls_made: Set(run.calls_made as i32),
            bytes_in: Set(run.bytes_in as i64),
            pages_fetched: Set(run.pages_fetched as i32),
            budget_snapshot: Set(run.budget_snapshot.clone()),
            timings: Set(run.timings.clone()),
            draft: Set(run.draft),
            versions: Set(run.versions.clone()),
            state_layer: Set(run.state_layer),
            ..Default::default()
        }
        .insert(&txn)
        .await
        .map_err(db_err("run::create"))?;

        for call in calls {
            run_calls::ActiveModel {
                id: Set(Uuid::new_v4()),
                run_id: Set(id),
                seq: Set(call.seq),
                instance_slug: Set(call.instance_slug.as_ref().map(|s| s.as_str().to_owned())),
                auth: Set(call.auth.clone()),
                api_call_slug: Set(call.api_call_slug.as_str().to_owned()),
                service_slug: Set(call.service_slug.as_str().to_owned()),
                method: Set(call.method.to_string()),
                url_redacted: Set(call.url_redacted.clone()),
                headers_redacted: Set(call.headers_redacted.clone()),
                body_redacted: Set(call.body_redacted.clone()),
                status_code: Set(call.status_code.map(|v| v as i32)),
                response_bytes: Set(call.response_bytes.map(|v| v as i64)),
                response_truncated: Set(call.response_truncated),
                error: Set(call.error.clone()),
                timings: Set(call.timings.clone()),
                ..Default::default()
            }
            .insert(&txn)
            .await
            .map_err(db_err("run::create"))?;
        }

        txn.commit().await.map_err(db_err("run::create"))?;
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
            query = query.filter(runs::Column::Status.eq(status_to_str(status)));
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
                    "DELETE FROM runs WHERE id IN \
                     (SELECT id FROM runs WHERE created_at < $1 LIMIT $2)",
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

/// The SQL twin of `authz::can_read_run`: the initiator, the owner of a personal run, and the
/// holder of `endpoint.<slug>.review` for a space run made through that endpoint.
fn visibility_cond(visibility: &RunVisibility) -> Condition {
    match visibility {
        RunVisibility::All => Condition::all(),
        RunVisibility::For {
            user_id,
            review_slugs,
        } => {
            let mut any = Condition::any()
                .add(runs::Column::OwnerId.eq(*user_id))
                .add(runs::Column::InitiatorUserId.eq(*user_id));
            if !review_slugs.is_empty() {
                any = any.add(
                    Condition::all()
                        .add(runs::Column::OwnerId.is_null())
                        .add(runs::Column::EndpointSlug.is_in(review_slugs.iter().cloned())),
                );
            }
            any
        }
    }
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

fn summary_to_model(row: runs::Model) -> Result<RunSummary, StoreError> {
    Ok(RunSummary {
        id: row.id,
        scope: Scope::from_owner(row.owner_id),
        initiator_user_id: row.initiator_user_id,
        endpoint_slug: parse_slug(&row.endpoint_slug)?,
        tool_name: row.tool_name,
        target_kind: str_to_target_kind(&row.target_kind)?,
        target_slug: parse_slug(&row.target_slug)?,
        status: str_to_status(&row.status)?,
        calls_made: row.calls_made as u32,
        bytes_in: row.bytes_in as u64,
        pages_fetched: row.pages_fetched as u32,
        created_at: row.created_at.with_timezone(&Utc),
    })
}

/// Builds the detail-route model. Clones `row` into [`summary_to_model`] rather than splitting
/// its fields by hand — `runs::Model` is a plain data row (`Clone`-derived, no I/O), so the clone
/// costs nothing worth avoiding, and this keeps the summary's own field mapping defined in
/// exactly one place.
fn detail_to_model(row: runs::Model) -> Result<RunDetail, StoreError> {
    let caller_kind = str_to_caller_kind(&row.caller_kind)?;
    let caller_id = row.caller_id.clone();
    let delegation = row.delegation.clone();
    let delegation_subject = row.delegation_subject.clone();
    let request_id = row.request_id.clone();
    let execution_start = row.execution_start.with_timezone(&Utc);
    let definition_snapshot = row.definition_snapshot.clone();
    let definition_digest = row.definition_digest.clone();
    let input_redacted = row.input_redacted.clone();
    let output_redacted = row.output_redacted.clone();
    let errors = row.errors.clone();
    let budget_snapshot = row.budget_snapshot.clone();
    let timings = row.timings.clone();
    let (draft, versions, state_layer) = (row.draft, row.versions.clone(), row.state_layer);
    Ok(RunDetail {
        summary: summary_to_model(row)?,
        caller_kind,
        caller_id,
        delegation,
        delegation_subject,
        request_id,
        execution_start,
        definition_snapshot,
        definition_digest,
        input_redacted,
        output_redacted,
        errors,
        budget_snapshot,
        timings,
        draft,
        versions,
        state_layer,
    })
}

fn call_to_model(row: run_calls::Model) -> Result<RunCall, StoreError> {
    let method = row.method.parse().map_err(|_| {
        StoreError::Malformed(format!(
            "run_calls.method: {:?} is not a valid HTTP method",
            row.method
        ))
    })?;
    Ok(RunCall {
        seq: row.seq,
        instance_slug: row.instance_slug.as_deref().map(parse_slug).transpose()?,
        auth: row.auth,
        api_call_slug: parse_slug(&row.api_call_slug)?,
        service_slug: parse_slug(&row.service_slug)?,
        method,
        url_redacted: row.url_redacted,
        headers_redacted: row.headers_redacted,
        status_code: row.status_code.map(|v| v as u16),
        response_bytes: row.response_bytes.map(|v| v as u64),
        response_truncated: row.response_truncated,
        error: row.error,
        response_body: row.body_redacted,
    })
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
