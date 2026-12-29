//! `runs` / `run_calls` rows to and from the store's own types, and the narrow read of a few
//! columns of many runs (`RunStore::states`) — split from `run.rs` to keep it under the line cap.

use std::collections::BTreeMap;

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QuerySelect, Set,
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
        rows.into_iter()
            .map(|(id, status, outcome)| {
                let outcome = outcome.as_deref().map(str_to_outcome).transpose()?;
                Ok((id, (str_to_state(&status)?, outcome)))
            })
            .collect()
    }
}

pub(super) fn summary_to_model(row: runs::Model) -> Result<RunSummary, StoreError> {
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

/// Builds the detail-route model. Clones `row` into [`summary_to_model`] rather than splitting
/// its fields by hand — `runs::Model` is a plain data row (`Clone`-derived, no I/O), so the clone
/// costs nothing worth avoiding, and this keeps the summary's own field mapping defined in
/// exactly one place.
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
