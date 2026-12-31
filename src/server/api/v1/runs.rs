//! `GET /api/v1/runs/{id}`, its SSE stream `/events` and `POST .../cancel` — the same visibility
//! as the admin API (`authz::can_read_run`: the initiator, a space token for its own runs, an
//! endpoint's reviewers, `admin`), answered `404` for anything else.
//!
//! The stream comes from the server's registry (2d keeps no `run_events` table): the events so
//! far, then live ones, ending with `done`. A run that already ended answers `done` at once. A
//! child run streams only its own subtree out of its root's events (R2d/O3: a reviewer of the child's
//! endpoint must not learn anything of its ancestors), and ends with a `done` of its own row once
//! the root ends — the registry announces only the root's end.

use std::collections::BTreeSet;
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
use crate::store::{RunDetail, RunStore, RunSummary, RunVisibility, outcome_to_str, state_to_str};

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
    let mut view = summary_view_v1(&d.summary);
    view["value"] = d.output_redacted.clone().unwrap_or(Value::Null);
    view["errors"] = d.errors.clone().unwrap_or(Value::Null);
    view
}

/// A run as `/api/v1` shows it in a list (issue #79): [`run_view`] without the detail-only
/// `value`, `errors` and `children` — `/api/v1/runs/{id}` has those.
pub(super) fn summary_view_v1(s: &RunSummary) -> Value {
    json!({
        "run_id": s.id,
        "endpoint": s.endpoint_slug.as_ref().map(|e| e.as_str()),
        "tool": s.tool_name,
        "status": state_to_str(s.status),
        "outcome": s.outcome.map(outcome_to_str),
        "parent_run_id": s.parent_run_id,
        "started_at": s.created_at.to_rfc3339(),
        "finished_at": s.finished_at.map(|t| t.to_rfc3339()),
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
    events_of(&state, &caller, id).await
}

/// The SSE stream of run `id` as `caller` may see it (a session's current run's too, Fáze 8).
pub(super) async fn events_of(
    state: &AppState,
    caller: &crate::server::identity::Caller,
    id: Uuid,
) -> Response {
    let runs = state.stores().run();
    let visibility = run_visibility(caller);
    let detail = match runs.get(&visibility, id).await {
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
        (None, false) => match runs.get(&visibility, id).await {
            Ok(Some((fresh, _))) => fresh,
            _ => detail,
        },
        _ => detail,
    };
    let stream: Box<dyn Stream<Item = Result<Event, Infallible>> + Send + Unpin> = match live {
        Some((history, rx)) => Box::new(live_stream(
            history,
            rx,
            Subtree::new(id, root),
            Reread { runs, visibility },
        )),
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

/// Which of a run tree's events the stream of run `id` shows: all of them for the root, else
/// `id`'s own calls and the children started under `id`'s subtree.
struct Subtree {
    id: Uuid,
    root: Uuid,
    members: BTreeSet<Uuid>,
}

impl Subtree {
    fn new(id: Uuid, root: Uuid) -> Self {
        Self {
            id,
            root,
            members: BTreeSet::from([id]),
        }
    }

    fn is_root(&self) -> bool {
        self.id == self.root
    }

    /// Whether `event` belongs to the stream. The root's `done` always passes: for a child it is
    /// the cue to answer the child's own `done` in its place.
    fn keep(&mut self, event: &RunEvent) -> bool {
        if self.is_root() {
            return true;
        }
        match event {
            RunEvent::Call { run_id, .. } | RunEvent::Output { run_id, .. } => {
                self.members.contains(run_id)
            }
            RunEvent::Child {
                run_id,
                parent_run_id,
            } => {
                let under = self.members.contains(parent_run_id);
                if under {
                    self.members.insert(*run_id);
                }
                under
            }
            RunEvent::Done { .. } => true,
        }
    }
}

/// Reads a child run's final state for its own `done`.
struct Reread {
    runs: RunStore,
    visibility: RunVisibility,
}

impl Reread {
    async fn done(&self, id: Uuid) -> Option<RunEvent> {
        match self.runs.get(&self.visibility, id).await {
            Ok(Some((d, _))) => Some(RunEvent::Done {
                run_id: id,
                status: d.summary.status,
                outcome: d.summary.outcome,
            }),
            Ok(None) => None,
            Err(e) => {
                tracing::error!(error = %e, "api v1: re-reading a child run failed");
                None
            }
        }
    }
}

/// History, then the live feed, up to and including `done` — filtered to `subtree`, whose `done`
/// is its own run's, never the root's.
fn live_stream(
    history: Vec<RunEvent>,
    rx: broadcast::Receiver<RunEvent>,
    mut subtree: Subtree,
    reread: Reread,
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
    let id = subtree.id;
    let whole_tree = subtree.is_root();
    let reread = std::sync::Arc::new(reread);
    let events = past
        .chain(live)
        .filter(move |e| std::future::ready(subtree.keep(e)))
        .filter_map(move |e| {
            let reread = std::sync::Arc::clone(&reread);
            async move {
                match e {
                    RunEvent::Done { .. } if !whole_tree => reread.done(id).await,
                    e => Some(e),
                }
            }
        });
    Box::pin(events.map(|e| Ok(sse_event(&e))))
}

fn sse_event(event: &RunEvent) -> Event {
    let data = serde_json::to_string(event).unwrap_or_else(|_| "{}".to_owned());
    Event::default().event(event.name()).data(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{RunOutcome, RunState};

    fn child(run_id: Uuid, parent_run_id: Uuid) -> RunEvent {
        RunEvent::Child {
            run_id,
            parent_run_id,
        }
    }

    fn call(run_id: Uuid) -> RunEvent {
        RunEvent::Call {
            run_id,
            seq: 0,
            name: "x".to_owned(),
            ok: true,
            status_code: Some(200),
        }
    }

    #[test]
    fn a_child_stream_keeps_only_its_subtree() {
        let [root, me, sibling, grandchild, cousin] = [1, 2, 3, 4, 5].map(Uuid::from_u128);
        let mut s = Subtree::new(me, root);
        let kept: Vec<bool> = [
            call(root),
            child(me, root),
            child(sibling, root),
            call(sibling),
            call(me),
            child(grandchild, me),
            call(grandchild),
            child(cousin, sibling),
            call(cousin),
        ]
        .iter()
        .map(|e| s.keep(e))
        .collect();
        assert_eq!(
            kept,
            [false, false, false, false, true, true, true, false, false]
        );
    }

    #[test]
    fn the_root_stream_keeps_everything() {
        let [root, other] = [1, 2].map(Uuid::from_u128);
        let mut s = Subtree::new(root, root);
        assert!(s.keep(&call(other)));
        assert!(s.keep(&child(other, other)));
        assert!(s.keep(&RunEvent::Done {
            run_id: root,
            status: RunState::Succeeded,
            outcome: Some(RunOutcome::Ok),
        }));
    }
}
