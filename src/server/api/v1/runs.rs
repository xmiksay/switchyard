//! `GET /api/v1/runs/{id}`, its SSE stream `/events` and `POST .../cancel` — the same visibility
//! as the admin API (`authz::can_read_run`: the initiator, a space token for its own runs, an
//! endpoint's reviewers, `admin`), answered `404` for anything else.
//!
//! The stream comes from the server's registry (2d keeps no `run_events` table): the events so
//! far, then live ones, ending with `done`. A run that already ended answers `done` at once; a
//! child run streams its root's events.

use std::convert::Infallible;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures::stream::{self, Stream, StreamExt};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::runtime::RunEvent;
use crate::server::api::access::run_visibility;
use crate::server::api::runs::{cancel_visible, summary_view};
use crate::server::state::AppState;
use crate::store::{RunDetail, outcome_to_str, state_to_str};

pub(super) async fn get_run(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Response {
    let caller = match super::bearer(&state, &headers).await {
        Ok(c) => c,
        Err(r) => return r.into_response(),
    };
    let visibility = run_visibility(&caller);
    let runs = state.stores().run();
    let detail = match runs.get(&visibility, id).await {
        Ok(Some((detail, _))) => detail,
        Ok(None) => return super::not_found(),
        Err(e) => {
            tracing::error!(error = %e, "api v1: reading a run failed");
            return super::internal();
        }
    };
    let children = match runs.children(&visibility, id).await {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(error = %e, "api v1: reading a run's children failed");
            return super::internal();
        }
    };
    let mut view = run_view(&detail);
    view["children"] = Value::Array(
        children
            .iter()
            .map(|c| serde_json::to_value(summary_view(c)).unwrap_or(Value::Null))
            .collect(),
    );
    (StatusCode::OK, Json(view)).into_response()
}

fn run_view(d: &RunDetail) -> Value {
    let s = &d.summary;
    json!({
        "run_id": s.id,
        "endpoint": s.endpoint_slug.as_str(),
        "tool": s.tool_name,
        "status": state_to_str(s.status),
        "outcome": s.outcome.map(outcome_to_str),
        "parent_run_id": s.parent_run_id,
        "started_at": s.created_at.to_rfc3339(),
        "finished_at": s.finished_at.map(|t| t.to_rfc3339()),
        "value": d.output_redacted,
        "errors": d.errors,
    })
}

pub(super) async fn cancel(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Response {
    let caller = match super::bearer(&state, &headers).await {
        Ok(c) => c,
        Err(r) => return r.into_response(),
    };
    match cancel_visible(&state, &caller, id).await {
        Ok(_) => (StatusCode::ACCEPTED, Json(json!({"run_id": id}))).into_response(),
        Err(crate::server::error::ApiError::NotFound(_)) => super::not_found(),
        Err(e) => e.into_response(),
    }
}

pub(super) async fn events(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Response {
    let caller = match super::bearer(&state, &headers).await {
        Ok(c) => c,
        Err(r) => return r.into_response(),
    };
    let runs = state.stores().run();
    let detail = match runs.get(&run_visibility(&caller), id).await {
        Ok(Some((detail, _))) => detail,
        Ok(None) => return super::not_found(),
        Err(e) => {
            tracing::error!(error = %e, "api v1: reading a run failed");
            return super::internal();
        }
    };
    let root = match runs.root_of(id).await {
        Ok(root) => root,
        Err(e) => {
            tracing::error!(error = %e, "api v1: finding a run's root failed");
            return super::internal();
        }
    };
    let live = if detail.summary.status.is_terminal() {
        None
    } else {
        state.runs.subscribe(root)
    };
    // It may have ended between the read and the subscription: read its final state again.
    let detail = match (&live, detail.summary.status.is_terminal()) {
        (None, false) => match runs.get(&run_visibility(&caller), id).await {
            Ok(Some((fresh, _))) => fresh,
            _ => detail,
        },
        _ => detail,
    };
    let stream: Box<dyn Stream<Item = Result<Event, Infallible>> + Send + Unpin> = match live {
        Some((history, rx)) => Box::new(live_stream(history, rx)),
        // Ended (or not running here): the row's own state is the whole story.
        None => Box::new(stream::iter([Ok(sse_event(&RunEvent::Done {
            run_id: id,
            status: detail.summary.status,
            outcome: detail.summary.outcome,
        }))])),
    };
    Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response()
}

/// History, then the live feed, up to and including `done`.
fn live_stream(
    history: Vec<RunEvent>,
    rx: broadcast::Receiver<RunEvent>,
) -> impl Stream<Item = Result<Event, Infallible>> + Send + Unpin {
    let ended_in_history = history.iter().any(|e| matches!(e, RunEvent::Done { .. }));
    let past = stream::iter(history);
    let live = stream::unfold((rx, ended_in_history), |(mut rx, ended)| async move {
        if ended {
            return None;
        }
        loop {
            match rx.recv().await {
                Ok(event) => {
                    let done = matches!(event, RunEvent::Done { .. });
                    return Some((event, (rx, done)));
                }
                // A slow subscriber skips what it missed rather than ending the stream.
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    });
    Box::pin(past.chain(live).map(|e| Ok(sse_event(&e))))
}

fn sse_event(event: &RunEvent) -> Event {
    let data = serde_json::to_string(event).unwrap_or_else(|_| "{}".to_owned());
    Event::default().event(event.name()).data(data)
}
