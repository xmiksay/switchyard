//! Writes `runs`/`run_calls` through `store::run`, redacting everything upstream-derived through
//! `http::redact` first — the recorder must never format a header map, URL or body itself.
//!
//! `run_calls.seq` is the **input index** of the batch this run's dispatch came from, never the
//! order results happened to complete or get recorded in — `BatchEntry::index` already *is* that
//! input index (fan_out restores it before this module ever sees the entries), so this module
//! only has to pass it through.

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::http::{CallResponse, redact_headers, redact_message, redact_url};
use crate::model::Slug;
use crate::resolve::EndpointPlan;
use crate::resolve::plan::PlannedTool;
use crate::store::StoreError;
use crate::store::{
    NewRun, NewRunCall, RunCaller, RunChannel, RunFinish, RunOutcome, RunState, RunTargetKind,
    Stores,
};

use super::budget::{BudgetMeter, snapshot_json};
use super::partial::{BatchEntry, ItemOutcome};
use super::snapshot::build_snapshot;

/// What a run is recorded with as it starts.
pub struct RunStart<'a> {
    pub plan: &'a EndpointPlan,
    pub tool: &'a PlannedTool,
    pub caller: &'a RunCaller,
    pub delegation: &'a crate::credential::Delegation,
    pub args: Value,
    pub execution_start: DateTime<Utc>,
    pub parent_run_id: Option<Uuid>,
    pub channel: RunChannel,
    pub review_lineage: Vec<Slug>,
    pub deadline_at: DateTime<Utc>,
    pub trigger_event_id: Option<Uuid>,
}

/// The `runs` row of a starting run.
pub fn new_run(run: RunStart<'_>) -> NewRun {
    let (target_kind, target_slug) = target_of(run.tool);
    NewRun {
        scope: run.plan.scope,
        endpoint_slug: run.plan.endpoint_slug().cloned(),
        tool_name: run.tool.name.clone(),
        target_kind,
        target_slug,
        initiator_user_id: run.caller.user_id,
        initiator_token_id: run.caller.token_id,
        caller_kind: run.caller.kind,
        caller_id: run.caller.id.clone(),
        delegation: run.delegation.kind_str().map(str::to_owned),
        delegation_subject: run.delegation.subject().map(str::to_owned),
        request_id: Uuid::new_v4().to_string(),
        definition_snapshot: build_snapshot(run.plan, run.tool),
        definition_digest: run.plan.digest.clone(),
        input_redacted: run.args,
        execution_start: run.execution_start,
        draft: run.plan.draft.is_some(),
        versions: json!(run.plan.versions),
        state_layer: run.plan.draft.as_ref().map(|d| d.layer.version),
        parent_run_id: run.parent_run_id,
        channel: run.channel,
        review_lineage: run.review_lineage,
        deadline_at: run.deadline_at,
        trigger_event_id: run.trigger_event_id,
        queued: matches!(
            run.tool.target,
            crate::resolve::plan::ToolTarget::Command(_)
                | crate::resolve::plan::ToolTarget::Agent(_)
        ),
        agent_slug: match &run.tool.target {
            crate::resolve::plan::ToolTarget::Agent(slug) => Some(slug.as_str().to_owned()),
            _ => None,
        },
    }
}

/// How a run ends: the terminal fields, plus one `run_calls` row per attempted request.
/// `extra_error` — the run-level entry (the body's own failure, a cancel, the watchdog) — joins the
/// per-call `errors[]`.
pub fn run_finish(
    status: RunState,
    outcome: Option<RunOutcome>,
    output_redacted: Option<Value>,
    entries: &[BatchEntry],
    meter: &BudgetMeter,
    elapsed: Option<Duration>,
    extra_error: Option<Value>,
) -> (RunFinish, Vec<NewRunCall>) {
    let mut errors = errors_json(entries);
    if let Some(extra) = extra_error {
        match &mut errors {
            Some(Value::Array(list)) => list.push(extra),
            _ => errors = Some(Value::Array(vec![extra])),
        }
    }
    let finish = RunFinish {
        status,
        outcome,
        output_redacted,
        errors,
        calls_made: meter.calls_made(),
        bytes_in: meter.bytes_in(),
        pages_fetched: meter.pages_fetched(),
        budget_snapshot: Some(snapshot_json(meter)),
        timings: elapsed.map(|d| json!({"elapsed_ms": d.as_millis() as u64})),
        exec: None,
    };
    (finish, entries.iter().filter_map(new_run_call).collect())
}

/// Everything [`record`] needs for a run that starts and finishes at once (the CLI's own
/// dispatch).
pub struct RunRecord<'a> {
    pub plan: &'a EndpointPlan,
    pub tool: &'a PlannedTool,
    pub caller: RunCaller,
    pub delegation: &'a crate::credential::Delegation,
    pub args: Value,
    pub output_redacted: Option<Value>,
    pub outcome: RunOutcome,
    pub entries: &'a [BatchEntry],
    pub meter: &'a BudgetMeter,
    pub elapsed: Option<Duration>,
}

/// Persists one already-finished CLI run and its per-request audit rows. Returns its id.
pub async fn record(stores: &Stores, run: RunRecord<'_>) -> Result<Uuid, StoreError> {
    let new = new_run(RunStart {
        plan: run.plan,
        tool: run.tool,
        caller: &run.caller,
        delegation: run.delegation,
        args: run.args,
        execution_start: run.meter.execution_start(),
        parent_run_id: None,
        channel: RunChannel::Cli,
        review_lineage: Vec::new(),
        deadline_at: Utc::now(),
        trigger_event_id: None,
    });
    let (finish, calls) = run_finish(
        RunState::of_outcome(run.outcome),
        Some(run.outcome),
        run.output_redacted,
        run.entries,
        run.meter,
        run.elapsed,
        None,
    );
    stores.run().create(&new, &finish, &calls).await
}

fn target_of(tool: &PlannedTool) -> (RunTargetKind, Slug) {
    match &tool.target {
        crate::resolve::plan::ToolTarget::Method { method, .. } => {
            (RunTargetKind::ApiCall, method.clone())
        }
        crate::resolve::plan::ToolTarget::Script(slug) => (RunTargetKind::Script, slug.clone()),
        crate::resolve::plan::ToolTarget::Nested { endpoint, .. } => {
            (RunTargetKind::Endpoint, endpoint.clone())
        }
        crate::resolve::plan::ToolTarget::Command(slug) => (RunTargetKind::Command, slug.clone()),
        crate::resolve::plan::ToolTarget::Agent(slug) => (RunTargetKind::Agent, slug.clone()),
    }
}

/// One `run_calls` row per **attempted** upstream request. Whether an entry gets a row is
/// structural, driven by what data each `ItemOutcome` actually carries, not by a comment
/// promising it: `Ok`/`BudgetCut` always did (both carry a full `DispatchOutcome`); `Failed` did
/// **only** when its `DispatchError` carries a [`super::dispatch::DispatchAttempt`] — set exactly
/// for the failure kinds that occur after `http::paginate` already returned real upstream pages
/// (a non-2xx status chief among them — see that type's own doc); `NotAttempted` never did, by
/// definition. This is what closes the regression where a non-2xx response (now `Failed`, once
/// `Ok`) silently stopped writing a row at all.
fn new_run_call(entry: &BatchEntry) -> Option<NewRunCall> {
    match &entry.outcome {
        ItemOutcome::Ok(outcome) => Some(row_from_pages(
            entry.index,
            (&outcome.instance_slug, &outcome.auth),
            &outcome.api_call_slug,
            &outcome.service_slug,
            &outcome.method,
            &outcome.pages,
            None,
        )),
        ItemOutcome::BudgetCut(axis, outcome) => Some(row_from_pages(
            entry.index,
            (&outcome.instance_slug, &outcome.auth),
            &outcome.api_call_slug,
            &outcome.service_slug,
            &outcome.method,
            &outcome.pages,
            Some(format!("budget exceeded: {axis:?}")),
        )),
        ItemOutcome::Failed(e) => e.attempt().map(|attempt| {
            row_from_pages(
                entry.index,
                (&attempt.instance_slug, &attempt.auth),
                &attempt.api_call_slug,
                &attempt.service_slug,
                &attempt.method,
                &attempt.pages,
                // The error is recorded *alongside* the attempt, never in place of it — the run's
                // `errors[]` (see `errors_json` below) already names the same failure by index,
                // but a `run_calls` row on its own (e.g. read back by `store::run::RunStore::get`
                // in isolation) should still say why it has no successful `value`.
                Some(redact_message(&e.to_string())),
            )
        }),
        ItemOutcome::NotAttempted(_) => None,
    }
}

/// The shared tail of [`new_run_call`]'s three producing arms: every field a `run_calls` row
/// needs that can be read off a plain `&[CallResponse]` plus the caller-supplied identity/error —
/// true of a completed [`super::dispatch::DispatchOutcome`] and of a
/// [`super::dispatch::DispatchAttempt`] alike.
fn row_from_pages(
    index: usize,
    (instance_slug, auth): (&Slug, &String),
    api_call_slug: &Slug,
    service_slug: &Slug,
    method: &::http::Method,
    pages: &[CallResponse],
    error: Option<String>,
) -> NewRunCall {
    let first_page = pages.first();
    let last_page = pages.last();

    let url_redacted = first_page.map(|p| redact_url(&p.url)).unwrap_or_default();
    let headers_redacted = Some(json!(redact_headers(
        &last_page.map(|p| p.headers.clone()).unwrap_or_default()
    )));
    let body_redacted = last_page.and_then(|p| serde_json::from_slice::<Value>(&p.body).ok());
    let response_bytes: u64 = pages.iter().map(|p| p.body.len() as u64).sum();
    let response_truncated = false; // truncation is a hard error in `http::body` (never silent), so a
    // recorded row never represents a *silently* truncated body.
    let status_code = last_page.map(|p| p.status.as_u16());

    NewRunCall {
        seq: index as i32,
        instance_slug: Some(instance_slug.clone()),
        auth: Some(auth.clone()),
        api_call_slug: api_call_slug.clone(),
        service_slug: service_slug.clone(),
        method: method.clone(),
        url_redacted,
        headers_redacted,
        body_redacted,
        status_code,
        response_bytes: Some(response_bytes),
        response_truncated,
        error,
        timings: None,
    }
}

/// The run-level `errors[]` envelope: every non-`Ok` entry, keyed by its input index — the plan's
/// own wording for the partial-failure shape.
///
/// `error` is the same tagged `{kind, message, ...}` object `script::bridge::entry_to_json`
/// returns to a script for the identical failure ([`ItemOutcome::error_object`],
/// `runtime::partial`) — not a second, independent flattening to prose. A caller of this crate's
/// own audit trail can now filter on `errors[].error.kind` (`"http_status"`, `"budget_exceeded"`,
/// ...) exactly as a script author already could, instead of string-matching the `message`.
fn errors_json(entries: &[BatchEntry]) -> Option<Value> {
    let errors: Vec<Value> = entries
        .iter()
        .filter(|e| !e.outcome.is_ok())
        .map(|e| {
            json!({
                "index": e.index,
                "name": e.name,
                // `!e.outcome.is_ok()` above is exactly `ItemOutcome::error_object`'s `Some`
                // condition, so this can only be `None` if that invariant breaks — a stray
                // `internal` tag is a far safer failure mode than a panic or an unwrap here.
                "error": e.outcome.error_object().unwrap_or_else(|| json!({"kind": "internal"})),
            })
        })
        .collect();
    if errors.is_empty() {
        None
    } else {
        Some(Value::Array(errors))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn errors_json_is_none_when_every_entry_succeeded() {
        let entries = vec![BatchEntry {
            index: 0,
            name: "a".into(),
            outcome: super::super::partial::ItemOutcome::Ok(sample_outcome()),
        }];
        assert!(errors_json(&entries).is_none());
    }

    #[test]
    fn errors_json_names_the_input_index_of_each_failure() {
        let entries = vec![
            BatchEntry {
                index: 0,
                name: "a".into(),
                outcome: super::super::partial::ItemOutcome::Ok(sample_outcome()),
            },
            BatchEntry {
                index: 1,
                name: "b".into(),
                outcome: super::super::partial::ItemOutcome::NotAttempted(
                    super::super::budget::BudgetAxis::Calls,
                ),
            },
        ];
        let errors = errors_json(&entries).expect("one failure");
        let arr = errors.as_array().expect("array");
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["index"], json!(1));
    }

    #[test]
    fn errors_json_carries_the_dispatch_error_kind_a_script_sees_too() {
        let entries = vec![BatchEntry {
            index: 0,
            name: "a".into(),
            outcome: super::super::partial::ItemOutcome::Failed(
                super::super::dispatch::DispatchError::NotDeclared { name: "a".into() },
            ),
        }];
        let errors = errors_json(&entries).expect("one failure");
        let err = &errors.as_array().expect("array")[0]["error"];
        assert_eq!(err["kind"], json!("not_declared"));
        assert!(err["message"].is_string(), "message present alongside kind");
    }

    #[test]
    fn errors_json_gives_a_budget_kind_to_a_never_attempted_item() {
        let entries = vec![BatchEntry {
            index: 0,
            name: "a".into(),
            outcome: super::super::partial::ItemOutcome::NotAttempted(
                super::super::budget::BudgetAxis::Calls,
            ),
        }];
        let errors = errors_json(&entries).expect("one failure");
        let err = &errors.as_array().expect("array")[0]["error"];
        assert_eq!(err["kind"], json!("budget_exceeded"));
        assert_eq!(err["attempted"], json!(false));
        assert!(err["message"].is_string());
    }

    #[test]
    fn errors_json_gives_a_budget_kind_to_a_budget_cut_item() {
        let entries = vec![BatchEntry {
            index: 0,
            name: "a".into(),
            outcome: super::super::partial::ItemOutcome::BudgetCut(
                super::super::budget::BudgetAxis::Bytes,
                sample_outcome(),
            ),
        }];
        let errors = errors_json(&entries).expect("one failure");
        let err = &errors.as_array().expect("array")[0]["error"];
        assert_eq!(err["kind"], json!("budget_exceeded"));
        assert_eq!(err["attempted"], json!(true));
    }

    fn sample_outcome() -> super::super::dispatch::DispatchOutcome {
        super::super::dispatch::DispatchOutcome {
            instance_slug: "crm".parse().unwrap(),
            auth: "none".to_owned(),
            api_call_slug: "call-a".parse().unwrap(),
            service_slug: "svc".parse().unwrap(),
            method: ::http::Method::GET,
            request_headers: BTreeMap::new(),
            request_body: None,
            pages: vec![],
            value: Value::Null,
        }
    }
}
