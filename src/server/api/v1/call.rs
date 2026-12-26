//! `POST /api/v1/{endpoint}/{tool}?wait=<seconds>` — runs a tool as an ordinary run
//! (`channel = http`) in the server's registry and waits for it up to `wait` (default 30 s,
//! capped at `SY_API_MAX_WAIT`). Ended in time: `200` with the result, whatever the outcome.
//! Still running: `202 {run_id, status: "running"}` and `Location: /api/v1/runs/{id}` — the run
//! carries on regardless of this request (R2d/T9).

use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::runtime::{RunResult, RunSpec};
use crate::server::state::AppState;
use crate::store::RunChannel;

/// The default `wait` (design §9).
const DEFAULT_WAIT: Duration = Duration::from_secs(30);

#[derive(Debug, Deserialize)]
pub(super) struct CallQuery {
    /// Seconds to wait for the run before answering `202`.
    pub(super) wait: Option<u64>,
}

pub(super) async fn call(
    State(state): State<AppState>,
    Path((endpoint, tool)): Path<(String, String)>,
    Query(q): Query<CallQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let caller = match super::bearer(&state, &headers).await {
        Ok(c) => c,
        Err(r) => return r.into_response(),
    };
    let plan = match super::callable_plan(&state, &caller, &endpoint).await {
        Ok(p) => p,
        Err(r) => return r.into_response(),
    };
    if plan.visible_tool(&tool, &caller.principal).is_none() {
        return super::not_found();
    }
    let args = match parse_args(&body) {
        Ok(a) => a,
        Err(message) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "invalid_arguments", "message": message})),
            )
                .into_response();
        }
    };
    let spec = RunSpec {
        plan: Arc::clone(&plan),
        tool,
        args,
        who: caller.principal.clone(),
        caller: caller.run_caller(),
        delegation: caller.delegation.clone(),
        channel: RunChannel::Http,
        parent: None,
        trigger: None,
    };
    let handle = match state.runs.launch(state.executor(), spec).await {
        Ok(h) => h,
        Err(crate::runtime::ExecutorError::ToolNotFound { .. }) => return super::not_found(),
        Err(e) => {
            tracing::error!(error = %e, "api v1: starting the run failed");
            return super::internal();
        }
    };
    answer(&state, handle, q.wait).await
}

/// `200` with the result if the run ends within `wait`, else `202` + `Location`.
pub(super) async fn answer(
    state: &AppState,
    mut handle: crate::runtime::registry::RunHandle,
    wait: Option<u64>,
) -> Response {
    let wait = wait_for(wait, state.cfg.api_max_wait);
    match handle.wait(Some(wait)).await {
        Some(result) => (StatusCode::OK, Json(result_view(&result))).into_response(),
        None => {
            let id = handle.id();
            let mut response = (
                StatusCode::ACCEPTED,
                Json(json!({"run_id": id, "status": "running"})),
            )
                .into_response();
            if let Ok(location) = HeaderValue::from_str(&format!("/api/v1/runs/{id}")) {
                response.headers_mut().insert(header::LOCATION, location);
            }
            response
        }
    }
}

/// The requested wait, capped at the operator's maximum.
pub(super) fn wait_for(requested: Option<u64>, max: Duration) -> Duration {
    requested
        .map(Duration::from_secs)
        .unwrap_or(DEFAULT_WAIT)
        .min(max)
}

/// An empty body is `{}`; anything else must be a JSON object.
pub(super) fn parse_args(body: &[u8]) -> Result<Value, String> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    match serde_json::from_slice::<Value>(body) {
        Ok(v @ Value::Object(_)) => Ok(v),
        Ok(Value::Null) => Ok(json!({})),
        Ok(_) => Err("the body must be a JSON object of arguments".to_owned()),
        Err(e) => Err(format!("the body is not JSON: {e}")),
    }
}

/// A finished run as the API answers it.
pub(super) fn result_view(r: &RunResult) -> Value {
    json!({
        "run_id": r.run_id,
        "status": r.status,
        "outcome": r.outcome,
        "value": r.value,
        "error": r.error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wait_defaults_to_thirty_seconds_and_is_capped() {
        let max = Duration::from_secs(120);
        assert_eq!(wait_for(None, max), Duration::from_secs(30));
        assert_eq!(wait_for(Some(0), max), Duration::ZERO);
        assert_eq!(wait_for(Some(9999), max), max);
    }

    #[test]
    fn only_an_object_or_nothing_is_arguments() {
        assert_eq!(parse_args(b"").unwrap(), json!({}));
        assert_eq!(parse_args(b"  \n").unwrap(), json!({}));
        assert_eq!(parse_args(b"null").unwrap(), json!({}));
        assert_eq!(parse_args(br#"{"a":1}"#).unwrap(), json!({"a": 1}));
        assert!(parse_args(b"[1]").is_err());
        assert!(parse_args(b"{").is_err());
    }
}
