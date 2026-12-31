//! `/api/state` (issue #81, session only): browse and edit script state. A request names its
//! partition with `?partition=space|personal|draft:<version id>` (default `space`) and an entry
//! with `namespace` + `key` query parameters (both free text up to 256 bytes, so never path
//! segments):
//!
//! - `GET /api/state/partitions` — what the caller may pick: `{max_keys, partitions: [...]}`.
//! - `GET /api/state` — one partition's keys under the list contract (#64), never a value.
//! - `GET /api/state/entry` — one entry; a `value` entry with its value, a `hash` one never.
//! - `PUT /api/state/entry` — `{value}` or `{hash}` (the plaintext, stored as argon2id), with
//!   `ttl_ms` (absent: keep the entry's expiry; `null`: none) and `expected_version` (CAS, `0`:
//!   only if absent).
//! - `PATCH /api/state/entry` — `{ttl_ms}`, required (`null`: no expiry), `expected_version`
//!   optional.
//! - `DELETE /api/state/entry` — `204`; `expected_version` (query parameter, optional, `≥ 1`)
//!   makes it a compare-and-delete; a missing key is `404` whatever it says.
//!
//! A stale `expected_version` is `409`, a negative one (or a delete's `0`) `422`. Every route
//! refuses an unknown query parameter (`400`, like the list contract) or body field (`422`): a
//! misspelled `partition` must never fall back to the space. An entry comes back with `writable`
//! (the caller may change its partition). An edit of a draft layer whose version was
//! decided meanwhile is `404`, like a missing partition.
//!
//! Rights are [`crate::authz::can_read_state`] / `can_write_state`; every write goes through the
//! store's locked write path and is audited without its value (`StateStore::set_by`, m0024).
//! The MCP control plane's `state.*` tools call the `*_as` functions here.

use axum::extract::{Query, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::Value;

use crate::authz::StateRealm;
use crate::model::{StateDeleteOutcome, StateTtl, StateWrite, StateWriteOutcome};
use crate::script::state::{StateOp, WriteOpts, expected_in_range, ttl_in_range, validate};
use crate::server::state::AppState;
use crate::store::StateEdit;

use super::list_page::{Listed, apply};
use super::list_query::{ListQuery, Page};
use super::script_state_args::NoParams;
pub(crate) use super::script_state_args::{EntryAddr, StateDelete, StateRetime, StateSet, present};
use super::script_state_partitions::partitions_as;
use super::script_state_views::{
    PartitionsView, Resolved, StateEntryView, StateKeyView, edit_err, resolve,
};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/state", get(list))
        .route("/state/partitions", get(partitions))
        .route(
            "/state/entry",
            get(get_entry).put(set).patch(retime).delete(remove),
        )
}

fn entry_missing(a: &EntryAddr) -> ApiError {
    ApiError::NotFound(format!(
        "state entry {:?}/{:?} not found",
        a.namespace, a.key
    ))
}

/// One partition's keys under the list contract; `partition` picks it (one value).
pub(crate) async fn list_as(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
) -> Result<Page<StateKeyView>, ApiError> {
    let mut q = q.clone();
    let chosen = q.facets.remove("partition").unwrap_or_default();
    if chosen.len() > 1 {
        return Err(ApiError::BadRequest("partition: name one partition".into()));
    }
    let r = resolve(state, caller, chosen.first().map(String::as_str)).await?;
    let rows = state
        .stores()
        .state()
        .list(r.part)
        .await
        .map_err(ApiError::from_store)?;
    Ok(apply(
        &q,
        rows.into_iter().map(StateKeyView::from).collect(),
    ))
}

pub(crate) async fn get_as(
    state: &AppState,
    caller: &Caller,
    a: &EntryAddr,
) -> Result<StateEntryView, ApiError> {
    let r = resolve(state, caller, a.partition.as_deref()).await?;
    read(state, &r, a).await
}

async fn read(state: &AppState, r: &Resolved, a: &EntryAddr) -> Result<StateEntryView, ApiError> {
    let row = state
        .stores()
        .state()
        .row(r.part, &a.namespace, &a.key)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| entry_missing(a))?;
    Ok(StateEntryView::new(r.name, r.can_write, row))
}

fn check_ttl(ttl: Option<i64>) -> Result<(), ApiError> {
    ttl.map_or(Ok(()), ttl_in_range)
        .map_err(|m| ApiError::Unprocessable(vec![m]))
}

fn check_expected(expected: Option<i64>) -> Result<(), ApiError> {
    expected
        .map_or(Ok(()), expected_in_range)
        .map_err(|m| ApiError::Unprocessable(vec![m]))
}

fn conflict() -> ApiError {
    ApiError::Conflict("the entry changed since expected_version; read it again".into())
}

/// The script path's own checks (name lengths, value size, TTL range) for a person's write; a
/// refusal names the problem, never the value.
fn check_write(
    state: &AppState,
    a: &EntryAddr,
    write: &StateWrite,
    ttl: Option<i64>,
) -> Result<(), ApiError> {
    let (value, mode) = match write {
        StateWrite::Value(v) => (v.clone(), write.mode()),
        StateWrite::Hash(s) => (Value::String(s.clone()), write.mode()),
    };
    let op = StateOp::Set {
        ns: a.namespace.clone(),
        key: a.key.clone(),
        value,
        opts: WriteOpts { ttl_ms: ttl, mode },
    };
    validate(&op, &state.cfg.state).map_err(|refusal| {
        let message = refusal["message"].as_str().unwrap_or("invalid state write");
        ApiError::Unprocessable(vec![message.to_owned()])
    })
}

fn edit<'a>(caller: &Caller, r: &Resolved, a: &'a EntryAddr) -> StateEdit<'a> {
    StateEdit {
        actor: caller.principal.user_id(),
        part: r.part,
        namespace: &a.namespace,
        key: &a.key,
        layer_author: match r.realm {
            StateRealm::Draft { author } => author,
            StateRealm::Space | StateRealm::Personal(_) => None,
        },
    }
}

fn written(state: &AppState, out: StateWriteOutcome) -> Result<(), ApiError> {
    match out {
        StateWriteOutcome::Written(_) => Ok(()),
        StateWriteOutcome::VersionMismatch => Err(conflict()),
        StateWriteOutcome::KeyLimit => Err(ApiError::Unprocessable(vec![format!(
            "state holds the maximum of {} keys (SY_STATE_MAX_KEYS)",
            state.cfg.state.max_keys
        )])),
    }
}

pub(crate) async fn set_as(
    state: &AppState,
    caller: &Caller,
    a: &EntryAddr,
    body: StateSet,
) -> Result<StateEntryView, ApiError> {
    let r = resolve(state, caller, a.partition.as_deref()).await?;
    r.check_writable(caller)?;
    let write = match (body.value, body.hash) {
        (Some(v), None) => StateWrite::Value(v),
        (None, Some(h)) => StateWrite::Hash(h),
        _ => {
            return Err(ApiError::Unprocessable(vec![
                "give exactly one of value (JSON) or hash (the plaintext to hash)".into(),
            ]));
        }
    };
    // Absent: the entry keeps the expiry it has, read under the write's lock.
    let ttl = body.ttl_ms.map_or(StateTtl::Keep, StateTtl::Set);
    let checked = match ttl {
        StateTtl::Set(t) => t,
        StateTtl::Keep => None,
    };
    check_write(state, a, &write, checked)?;
    check_expected(body.expected_version)?;
    let out = state
        .stores()
        .state()
        .set_by(
            edit(caller, &r, a),
            write,
            ttl,
            state.cfg.state.max_keys,
            body.expected_version,
        )
        .await
        .map_err(edit_err(&r))?;
    written(state, out)?;
    read(state, &r, a).await
}

pub(crate) async fn retime_as(
    state: &AppState,
    caller: &Caller,
    a: &EntryAddr,
    body: StateRetime,
) -> Result<StateEntryView, ApiError> {
    let r = resolve(state, caller, a.partition.as_deref()).await?;
    r.check_writable(caller)?;
    let ttl = body.ttl_ms.ok_or_else(|| {
        ApiError::Unprocessable(vec!["ttl_ms is required; null removes the expiry".into()])
    })?;
    check_ttl(ttl)?;
    check_expected(body.expected_version)?;
    let out = state
        .stores()
        .state()
        .retime_by(
            edit(caller, &r, a),
            ttl,
            state.cfg.state.max_keys,
            body.expected_version,
        )
        .await
        .map_err(edit_err(&r))?
        .ok_or_else(|| entry_missing(a))?;
    written(state, out)?;
    read(state, &r, a).await
}

pub(crate) async fn delete_as(
    state: &AppState,
    caller: &Caller,
    d: &StateDelete,
) -> Result<(), ApiError> {
    let a = &d.addr();
    let r = resolve(state, caller, a.partition.as_deref()).await?;
    r.check_writable(caller)?;
    check_expected(d.expected_version)?;
    if d.expected_version == Some(0) {
        return Err(ApiError::Unprocessable(vec![
            "expected_version 0 (only if absent) means nothing for a delete; give the entry's version"
                .into(),
        ]));
    }
    let out = state
        .stores()
        .state()
        .delete_by(edit(caller, &r, a), d.expected_version)
        .await
        .map_err(edit_err(&r))?;
    match out {
        StateDeleteOutcome::Deleted => Ok(()),
        StateDeleteOutcome::Missing => Err(entry_missing(a)),
        StateDeleteOutcome::VersionMismatch => Err(conflict()),
    }
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<StateKeyView>>, ApiError> {
    let q = ListQuery::from_raw(&StateKeyView::SPEC, raw.as_deref())?;
    Ok(Json(list_as(&state, &caller, &q).await?))
}

async fn partitions(
    State(state): State<AppState>,
    caller: Caller,
    Query(NoParams {}): Query<NoParams>,
) -> Result<Json<PartitionsView>, ApiError> {
    Ok(Json(partitions_as(&state, &caller).await?))
}

async fn get_entry(
    State(state): State<AppState>,
    caller: Caller,
    Query(a): Query<EntryAddr>,
) -> Result<Json<StateEntryView>, ApiError> {
    Ok(Json(get_as(&state, &caller, &a).await?))
}

async fn set(
    State(state): State<AppState>,
    caller: Caller,
    Query(a): Query<EntryAddr>,
    Json(body): Json<StateSet>,
) -> Result<Json<StateEntryView>, ApiError> {
    Ok(Json(set_as(&state, &caller, &a, body).await?))
}

async fn retime(
    State(state): State<AppState>,
    caller: Caller,
    Query(a): Query<EntryAddr>,
    Json(body): Json<StateRetime>,
) -> Result<Json<StateEntryView>, ApiError> {
    Ok(Json(retime_as(&state, &caller, &a, body).await?))
}

async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Query(d): Query<StateDelete>,
) -> Result<StatusCode, ApiError> {
    delete_as(&state, &caller, &d).await?;
    Ok(StatusCode::NO_CONTENT)
}
