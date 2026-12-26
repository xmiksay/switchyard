//! `GET /api/runs/{id}/output?after_seq=&limit=&stream=` (roadmap Fáze 6): a command run's live
//! output as stored in `run_events` — masked lines, oldest first — for whoever may read the run.
//! The SPA polls it while the run is open; `/api/v1/runs/{id}/events` streams the same lines as
//! `output` events. `stream` (Fáze 8) keeps only the listed streams (`chat,input`: an agent
//! run's transcript).

use axum::extract::{Path, Query, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::server::state::AppState;

use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new().route("/runs/{id}/output", get(output))
}

#[derive(Debug, Deserialize)]
struct OutputQuery {
    #[serde(default)]
    after_seq: i64,
    limit: Option<u64>,
    /// Comma-separated stream names; none: every stream.
    stream: Option<String>,
}

#[derive(Debug, Serialize)]
struct OutputLine {
    seq: u32,
    stream: String,
    line: String,
}

async fn output(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<Uuid>,
    Query(q): Query<OutputQuery>,
) -> Result<Json<Vec<OutputLine>>, ApiError> {
    let visibility = super::access::run_visibility(&caller);
    let runs = state.stores().run();
    runs.get(&visibility, id)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| ApiError::NotFound(format!("run {id} not found")))?;
    let lines = runs
        .events_of(
            id,
            q.after_seq,
            q.limit.unwrap_or(1000).min(5000),
            q.stream
                .as_deref()
                .map(|s| s.split(',').map(str::to_owned).collect()),
        )
        .await
        .map_err(ApiError::from_store)?;
    Ok(Json(
        lines
            .into_iter()
            .map(|(seq, stream, line)| OutputLine { seq, stream, line })
            .collect(),
    ))
}
