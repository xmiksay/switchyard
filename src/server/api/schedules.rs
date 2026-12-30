//! `GET/POST /api/schedules`, `GET/PUT/DELETE /api/schedules/{slug}`, `GET
//! /api/schedules/{slug}/firings`, `POST /api/schedules/{slug}/run` ("run now") and `GET
//! /api/schedules/preview?cron=&tz=` (roadmap Fáze 3). Not versioned, like hooks: a space
//! schedule is `admin`'s; an enabled one must check (`422`) and gets its next due time on save.

use axum::extract::{Path, Query, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::model::TagKind;
use crate::model::{ScheduleDef, TriggerKind};
use crate::server::state::AppState;
use crate::server::triggers::scheduler::start;
use crate::store::{FiringRecord, FiringStatus, RunOutcome, RunState, ScheduleWrite};
use crate::trigger::cron;

use super::list_page::{Listed, page_tagged};
use super::list_query::{ListQuery, Page};
use super::object_tags::{Tagged, tag_one};
use super::triggers::{self, Proposed, TriggerHead};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/schedules", get(list).post(create))
        .route("/schedules/preview", get(preview))
        .route("/schedules/{slug}", get(get_one).put(update).delete(remove))
        .route("/schedules/{slug}/firings", get(firings))
        .route("/schedules/{slug}/run", post(run_now))
}

#[derive(Debug, Deserialize)]
pub struct ScheduleBody {
    #[serde(default)]
    slug: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    script: Option<String>,
    #[serde(default = "empty_args")]
    args: Value,
    cron: String,
    #[serde(default = "utc")]
    timezone: String,
    #[serde(default)]
    enabled: bool,
}

fn empty_args() -> Value {
    json!({})
}

fn utc() -> String {
    "UTC".to_owned()
}

#[derive(Debug, Serialize)]
pub struct ScheduleView {
    #[serde(flatten)]
    pub(crate) head: TriggerHead,
    pub(crate) args: Value,
    pub(crate) cron: String,
    pub(crate) timezone: String,
    pub(crate) next_run_at: Option<String>,
}

fn view(s: &ScheduleDef) -> ScheduleView {
    ScheduleView {
        head: triggers::head(
            &s.slug,
            &s.description,
            &s.target,
            s.enabled,
            &s.problems,
            s.created_at,
            s.updated_at,
        ),
        args: s.args.clone(),
        cron: s.cron.clone(),
        timezone: s.timezone.clone(),
        next_run_at: s.next_run_at.map(|t| t.to_rfc3339()),
    }
}

pub(crate) async fn readable(
    state: &AppState,
    caller: &Caller,
    slug: &str,
) -> Result<ScheduleDef, ApiError> {
    let parsed = triggers::parse_slug(slug).map_err(|_| triggers::not_found(slug))?;
    let s = state
        .stores()
        .schedule()
        .get(&parsed)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| triggers::not_found(slug))?;
    triggers::read(caller, slug)?;
    Ok(s)
}

async fn managed(state: &AppState, caller: &Caller, slug: &str) -> Result<ScheduleDef, ApiError> {
    let s = readable(state, caller, slug).await?;
    triggers::manage(caller, slug)?;
    Ok(s)
}

pub(crate) async fn list_visible(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
) -> Result<Page<Tagged<ScheduleView>>, ApiError> {
    triggers::read(caller, "")?;
    let found = state
        .stores()
        .schedule()
        .all()
        .await
        .map_err(ApiError::from_store)?;
    let views = found.iter().map(view).collect();
    page_tagged(state, TagKind::Schedule, q, views, |v| v.head.slug.clone()).await
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<Tagged<ScheduleView>>>, ApiError> {
    let q = ListQuery::from_raw(&ScheduleView::SPEC, raw.as_deref())?;
    Ok(Json(list_visible(&state, &caller, &q).await?))
}

async fn get_one(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<Tagged<ScheduleView>>, ApiError> {
    let Json(view) = get_one_view(State(state.clone()), caller, Path(slug.clone())).await?;
    Ok(Json(tag_one(&state, TagKind::Schedule, view, &slug).await?))
}

async fn get_one_view(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<ScheduleView>, ApiError> {
    Ok(Json(view(&readable(&state, &caller, &slug).await?)))
}

/// The write a body asks for, after the cron, the zone and the static check.
async fn write_of(
    state: &AppState,
    body: &ScheduleBody,
) -> Result<(ScheduleWrite, Vec<String>), ApiError> {
    let errors = cron::validate(&body.cron, &body.timezone);
    if !errors.is_empty() {
        return Err(ApiError::Validation(errors));
    }
    if !body.args.is_object() {
        return Err(ApiError::BadRequest("args must be an object".into()));
    }
    let target = triggers::target(state, body.script.as_deref()).await?;
    let problems = triggers::check(
        state,
        Proposed {
            kind: TriggerKind::Schedule,
            target: target.as_ref(),
            args: &body.args,
            enabled: body.enabled,
        },
    )
    .await?;
    let next_run_at = if body.enabled {
        let parsed = cron::parse(&body.cron).map_err(|e| ApiError::Validation(vec![e]))?;
        let zone = cron::zone(&body.timezone).map_err(|e| ApiError::Validation(vec![e]))?;
        Some(cron::next_after(&parsed, zone, Utc::now()).ok_or_else(|| {
            ApiError::Unprocessable(vec!["the cron expression never comes due".into()])
        })?)
    } else {
        None
    };
    let write = ScheduleWrite {
        description: body.description.clone(),
        script: target.map(|t| t.script),
        args: body.args.clone(),
        cron: body.cron.trim().to_owned(),
        timezone: body.timezone.clone(),
        next_run_at,
    };
    Ok((write, problems))
}

async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<ScheduleBody>,
) -> Result<(StatusCode, Json<ScheduleView>), ApiError> {
    triggers::manage(&caller, "")?;
    let slug = triggers::parse_slug(body.slug.as_deref().unwrap_or_default())?;
    let (write, problems) = write_of(&state, &body).await?;
    state
        .stores()
        .schedule()
        .create_with(&slug, &write, &problems, Some(caller.id()))
        .await
        .map_err(ApiError::from_store)?;
    state.triggers.schedules.notify_one();
    let s = readable(&state, &caller, slug.as_str()).await?;
    Ok((StatusCode::CREATED, Json(view(&s))))
}

async fn update(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<ScheduleBody>,
) -> Result<Json<ScheduleView>, ApiError> {
    let s = managed(&state, &caller, &slug).await?;
    let (write, problems) = write_of(&state, &body).await?;
    state
        .stores()
        .schedule()
        .update_with(s.id, &write, &problems)
        .await
        .map_err(ApiError::from_store)?;
    state.triggers.schedules.notify_one();
    Ok(Json(view(&readable(&state, &caller, &slug).await?)))
}

async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<StatusCode, ApiError> {
    let s = managed(&state, &caller, &slug).await?;
    state
        .stores()
        .schedule()
        .delete(s.id)
        .await
        .map_err(ApiError::from_store)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Serialize)]
pub struct FiringView {
    id: Uuid,
    scheduled_for: String,
    fired_at: String,
    status: String,
    run_id: Option<Uuid>,
    /// The started run's lifecycle state; `None` without a run (or once it was purged).
    run_status: Option<RunState>,
    /// The started run's outcome; `None` until it finished, or without a run.
    run_outcome: Option<RunOutcome>,
    error: Option<String>,
}

fn firing_view(f: &FiringRecord, run: Option<(RunState, Option<RunOutcome>)>) -> FiringView {
    FiringView {
        id: f.id,
        scheduled_for: f.scheduled_for.to_rfc3339(),
        fired_at: f.fired_at.to_rfc3339(),
        status: f.status.clone(),
        run_id: f.run_id,
        run_status: run.map(|r| r.0),
        run_outcome: run.and_then(|r| r.1),
        error: f.error.clone(),
    }
}

async fn firings(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<Vec<FiringView>>, ApiError> {
    let s = readable(&state, &caller, &slug).await?;
    triggers::review(&caller, TriggerKind::Schedule, &s.slug)?;
    let rows = state
        .stores()
        .schedule()
        .firings(s.id, 100)
        .await
        .map_err(ApiError::from_store)?;
    let runs = triggers::run_states(&state, rows.iter().filter_map(|f| f.run_id)).await?;
    Ok(Json(
        rows.iter()
            .map(|f| firing_view(f, f.run_id.and_then(|id| runs.get(&id).copied())))
            .collect(),
    ))
}

/// "Run now": a `manual` firing, under the overlap rule (a still running previous run makes it
/// `skipped`, `409`).
async fn run_now(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let s = managed(&state, &caller, &slug).await?;
    let schedules = state.stores().schedule();
    let now = Utc::now();
    let busy = schedules
        .running(s.id)
        .await
        .map_err(ApiError::from_store)?;
    let status = if busy {
        FiringStatus::Skipped
    } else {
        FiringStatus::Manual
    };
    let firing = schedules
        .record_firing(s.id, now, status, None)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| ApiError::Conflict("a firing for this instant exists".into()))?;
    if busy {
        return Err(ApiError::Conflict(
            "the previous run is still running: skipped".into(),
        ));
    }
    let run = start(&state, &s, firing, now, now).await;
    let (status, body) = match run {
        Some(handle) => (
            StatusCode::ACCEPTED,
            json!({"firing_id": firing, "run_id": handle.id()}),
        ),
        None => {
            let error = state
                .stores()
                .schedule()
                .firings(s.id, 10)
                .await
                .ok()
                .and_then(|f| f.into_iter().find(|f| f.id == firing))
                .and_then(|f| f.error);
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({"firing_id": firing, "errors": [error.unwrap_or_default()]}),
            )
        }
    };
    Ok((status, Json(body)))
}

#[derive(Debug, Deserialize)]
pub struct PreviewQuery {
    cron: String,
    #[serde(default = "utc")]
    tz: String,
}

/// The next five due times (any `member`).
async fn preview(
    _caller: Caller,
    Query(q): Query<PreviewQuery>,
) -> Result<Json<Vec<String>>, ApiError> {
    let times =
        cron::preview(&q.cron, &q.tz, Utc::now(), 5).map_err(|e| ApiError::Validation(vec![e]))?;
    Ok(Json(times.iter().map(|t| t.to_rfc3339()).collect()))
}
