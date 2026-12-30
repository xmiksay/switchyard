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
//! - `PATCH /api/state/entry` — `{ttl_ms}` (`null`: no expiry), `expected_version` optional.
//! - `DELETE /api/state/entry` — `204`.
//!
//! Rights are [`crate::authz::can_read_state`] / `can_write_state`; every write goes through the
//! store's locked write path and is audited without its value (`StateStore::set_by`, m0024).
//! The MCP control plane's `state.*` tools call the `*_as` functions here.

use axum::extract::{Query, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::model::{StateWrite, StateWriteOutcome};
use crate::script::state::{MAX_TTL_MS, StateOp, WriteOpts, validate};
use crate::server::state::AppState;
use crate::store::StateEdit;

use super::list_page::{Listed, apply};
use super::list_query::{ListQuery, Page};
use super::script_state_partitions::partitions_as;
use super::script_state_views::{PartitionsView, Resolved, StateEntryView, StateKeyView, resolve};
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

/// An entry's address.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct EntryAddr {
    #[serde(default)]
    pub partition: Option<String>,
    pub namespace: String,
    pub key: String,
}

/// A present JSON `null` is `Some(Null)` / `Some(None)`, not "absent".
pub(crate) fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// `PUT /api/state/entry`'s body.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StateSet {
    #[serde(default, deserialize_with = "present")]
    pub value: Option<Value>,
    #[serde(default)]
    pub hash: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub ttl_ms: Option<Option<i64>>,
    #[serde(default)]
    pub expected_version: Option<i64>,
}

/// `PATCH /api/state/entry`'s body.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StateRetime {
    #[serde(default)]
    pub ttl_ms: Option<i64>,
    #[serde(default)]
    pub expected_version: Option<i64>,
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
    Ok(StateEntryView::new(r.name, row))
}

fn check_ttl(ttl: Option<i64>) -> Result<(), ApiError> {
    match ttl {
        Some(t) if !(1..=MAX_TTL_MS).contains(&t) => Err(ApiError::Unprocessable(vec![format!(
            "ttl_ms must be positive and at most {MAX_TTL_MS}"
        )])),
        _ => Ok(()),
    }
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
    }
}

fn written(state: &AppState, out: StateWriteOutcome) -> Result<(), ApiError> {
    match out {
        StateWriteOutcome::Written(_) => Ok(()),
        StateWriteOutcome::VersionMismatch => Err(ApiError::Conflict(
            "the entry changed since expected_version; read it again".into(),
        )),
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
    r.writable(caller)?;
    let write = match (body.value, body.hash) {
        (Some(v), None) => StateWrite::Value(v),
        (None, Some(h)) => StateWrite::Hash(h),
        _ => {
            return Err(ApiError::Unprocessable(vec![
                "give exactly one of value (JSON) or hash (the plaintext to hash)".into(),
            ]));
        }
    };
    let store = state.stores().state();
    let ttl = match body.ttl_ms {
        Some(ttl) => ttl,
        // Absent: the entry keeps the expiry it has (what is left of it).
        None => store
            .row(r.part, &a.namespace, &a.key)
            .await
            .map_err(ApiError::from_store)?
            .and_then(|row| row.expires_at)
            .map(|at| (at - chrono::Utc::now()).num_milliseconds().max(1)),
    };
    check_write(state, a, &write, ttl)?;
    if body.expected_version.is_some_and(|v| v < 0) {
        return Err(ApiError::Unprocessable(vec![
            "expected_version must be 0 or a version".into(),
        ]));
    }
    let out = store
        .set_by(
            edit(caller, &r, a),
            write,
            ttl,
            state.cfg.state.max_keys,
            body.expected_version,
        )
        .await
        .map_err(ApiError::from_store)?;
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
    r.writable(caller)?;
    check_ttl(body.ttl_ms)?;
    let out = state
        .stores()
        .state()
        .retime_by(edit(caller, &r, a), body.ttl_ms, body.expected_version)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| entry_missing(a))?;
    written(state, out)?;
    read(state, &r, a).await
}

pub(crate) async fn delete_as(
    state: &AppState,
    caller: &Caller,
    a: &EntryAddr,
) -> Result<(), ApiError> {
    let r = resolve(state, caller, a.partition.as_deref()).await?;
    r.writable(caller)?;
    let gone = state
        .stores()
        .state()
        .delete_by(edit(caller, &r, a))
        .await
        .map_err(ApiError::from_store)?;
    if gone { Ok(()) } else { Err(entry_missing(a)) }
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
    Query(a): Query<EntryAddr>,
) -> Result<StatusCode, ApiError> {
    delete_as(&state, &caller, &a).await?;
    Ok(StatusCode::NO_CONTENT)
}
