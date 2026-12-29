//! `runs` / `run_calls` rows to and from the store's own types, and the narrow read of a few
//! columns of many runs (`RunStore::states`) — split from `run.rs` to keep it under the line cap.

use std::collections::BTreeMap;

use chrono::Utc;
use sea_orm::prelude::DateTimeWithTimeZone;
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DerivePartialModel, EntityTrait,
    FromQueryResult, Iterable, QueryFilter, QuerySelect, Select, Set,
};
use uuid::Uuid;

use crate::entity::{run_calls, runs};
use crate::model::Scope;

use super::run_codec::{
    str_to_caller_kind, str_to_channel, str_to_outcome, str_to_state, str_to_target_kind,
};
use super::run_types::{NewRunCall, RunCall, RunDetail, RunOutcome, RunState, RunSummary};
use super::{RunStore, StoreError, db_err, parse_slug};

impl RunStore {
    /// The state and outcome of each run of `ids` that exists, in one query — what a page of
    /// trigger firings or deliveries shows of the runs it started.
    pub async fn states(
        &self,
        ids: &[Uuid],
    ) -> Result<BTreeMap<Uuid, (RunState, Option<RunOutcome>)>, StoreError> {
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let rows: Vec<(Uuid, String, Option<String>)> = runs::Entity::find()
            .select_only()
            .columns([
                runs::Column::Id,
                runs::Column::Status,
                runs::Column::Outcome,
            ])
            .filter(runs::Column::Id.is_in(ids.iter().copied()))
            .into_tuple()
            .all(&self.db)
            .await
            .map_err(db_err("run::states"))?;
        Ok(parse_states(rows))
    }
}

/// One run whose status or outcome does not parse is left out (and logged) rather than failing
/// the whole page of firings or deliveries that shows it.
fn parse_states(
    rows: Vec<(Uuid, String, Option<String>)>,
) -> BTreeMap<Uuid, (RunState, Option<RunOutcome>)> {
    rows.into_iter()
        .filter_map(|(id, status, outcome)| {
            let parsed = str_to_state(&status).and_then(|state| {
                let outcome = outcome.as_deref().map(str_to_outcome).transpose()?;
                Ok((state, outcome))
            });
            match parsed {
                Ok(v) => Some((id, v)),
                Err(e) => {
                    tracing::warn!(run_id = %id, error = %e, "run state unreadable, left out");
                    None
                }
            }
        })
        .collect()
}

/// `query` reading every column of a run but `inputs` (issue #51), which comes back `NULL`:
/// the detail's callers but `GET /api/runs/{id}` — a session's 50 ms poll among them — never
/// show it.
pub(super) fn without_inputs(query: Select<runs::Entity>) -> Select<runs::Entity> {
    query
        .select_only()
        .columns(runs::Column::iter().filter(|c| !matches!(c, runs::Column::Inputs)))
        .column_as(Expr::cust("NULL::jsonb"), "inputs")
}

/// The columns of a run a list shows: `.into_partial_model::<SummaryRow>()` reads only these,
/// never the run's snapshot, input, output or inputs (issue #51) — a page of runs stays small.
#[derive(DerivePartialModel, FromQueryResult)]
#[sea_orm(entity = "runs::Entity")]
pub(super) struct SummaryRow {
    id: Uuid,
    owner_id: Option<Uuid>,
    initiator_user_id: Option<Uuid>,
    initiator_token_id: Option<Uuid>,
    endpoint_slug: Option<String>,
    tool_name: String,
    target_kind: String,
    target_slug: String,
    status: String,
    outcome: Option<String>,
    parent_run_id: Option<Uuid>,
    channel: String,
    calls_made: i32,
    bytes_in: i64,
    pages_fetched: i32,
    created_at: DateTimeWithTimeZone,
    finished_at: Option<DateTimeWithTimeZone>,
}

impl From<runs::Model> for SummaryRow {
    fn from(r: runs::Model) -> Self {
        Self {
            id: r.id,
            owner_id: r.owner_id,
            initiator_user_id: r.initiator_user_id,
            initiator_token_id: r.initiator_token_id,
            endpoint_slug: r.endpoint_slug,
            tool_name: r.tool_name,
            target_kind: r.target_kind,
            target_slug: r.target_slug,
            status: r.status,
            outcome: r.outcome,
            parent_run_id: r.parent_run_id,
            channel: r.channel,
            calls_made: r.calls_made,
            bytes_in: r.bytes_in,
            pages_fetched: r.pages_fetched,
            created_at: r.created_at,
            finished_at: r.finished_at,
        }
    }
}

pub(super) fn summary_to_model(row: SummaryRow) -> Result<RunSummary, StoreError> {
    Ok(RunSummary {
        id: row.id,
        scope: Scope::from_owner(row.owner_id),
        initiator_user_id: row.initiator_user_id,
        initiator_token_id: row.initiator_token_id,
        endpoint_slug: row.endpoint_slug.as_deref().map(parse_slug).transpose()?,
        tool_name: row.tool_name,
        target_kind: str_to_target_kind(&row.target_kind)?,
        target_slug: parse_slug(&row.target_slug)?,
        status: str_to_state(&row.status)?,
        outcome: row.outcome.as_deref().map(str_to_outcome).transpose()?,
        parent_run_id: row.parent_run_id,
        channel: str_to_channel(&row.channel)?,
        calls_made: row.calls_made as u32,
        bytes_in: row.bytes_in as u64,
        pages_fetched: row.pages_fetched as u32,
        created_at: row.created_at.with_timezone(&Utc),
        finished_at: row.finished_at.map(|t| t.with_timezone(&Utc)),
    })
}

/// Builds the detail-route model; its summary goes through [`SummaryRow`], so the summary's own
/// field mapping is defined in exactly one place.
pub(super) fn detail_to_model(row: runs::Model) -> Result<RunDetail, StoreError> {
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
    let deadline_at = row.deadline_at.with_timezone(&Utc);
    let cancel_requested_at = row.cancel_requested_at.map(|t| t.with_timezone(&Utc));
    let trigger_event_id = row.trigger_event_id;
    let first_write_at = row.first_write_at.map(|t| t.with_timezone(&Utc));
    let exec = row.exec.clone();
    let inputs = row.inputs.clone();
    Ok(RunDetail {
        summary: summary_to_model(row.into())?,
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
        deadline_at,
        cancel_requested_at,
        trigger_event_id,
        first_write_at,
        exec,
        inputs,
    })
}

pub(super) async fn insert_call<K: ConnectionTrait>(
    conn: &K,
    run_id: Uuid,
    call: &NewRunCall,
) -> Result<(), StoreError> {
    run_calls::ActiveModel {
        id: Set(Uuid::new_v4()),
        run_id: Set(run_id),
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
    .insert(conn)
    .await
    .map_err(db_err("run::insert_call"))?;
    Ok(())
}

pub(super) fn call_to_model(row: run_calls::Model) -> Result<RunCall, StoreError> {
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
mod tests {
    use sea_orm::DatabaseBackend;

    use super::*;

    #[test]
    fn an_unparsable_run_state_is_left_out_not_fatal() {
        let (good, bad_status, bad_outcome) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let states = parse_states(vec![
            (good, "succeeded".into(), Some("ok".into())),
            (bad_status, "exploded".into(), None),
            (bad_outcome, "failed".into(), Some("weird".into())),
        ]);
        assert_eq!(states.keys().copied().collect::<Vec<_>>(), vec![good]);
    }

    #[test]
    fn a_list_reads_no_large_column() {
        let sql = runs::Entity::find()
            .into_partial_model::<SummaryRow>()
            .into_statement(DatabaseBackend::Postgres)
            .to_string();
        for col in [
            "inputs",
            "definition_snapshot",
            "input_redacted",
            "output_redacted",
            "exec",
        ] {
            assert!(!sql.contains(&format!("\"{col}\"")), "{col} in {sql}");
        }
        assert!(sql.contains("\"created_at\""), "{sql}");
    }

    #[test]
    fn a_detail_without_inputs_reads_null_in_their_place() {
        use sea_orm::QueryTrait;
        let sql = without_inputs(runs::Entity::find())
            .build(DatabaseBackend::Postgres)
            .to_string();
        assert!(!sql.contains("\"runs\".\"inputs\""), "{sql}");
        assert!(sql.contains("NULL::jsonb AS \"inputs\""), "{sql}");
        assert!(sql.contains("\"runs\".\"definition_snapshot\""), "{sql}");
    }
}
