//! `GET/POST /api/runners`, `PUT/DELETE /api/runners/{id}`, `POST /api/runners/{id}/revoke`
//! (roadmap Fáze 6, session only — like `/api/tokens`). A runner is not versioned: a change
//! counts at once (only for future dispatch). Registration shows the token exactly once, with
//! the command that starts the daemon. Revoking or deleting a runner ends its trust at once: its
//! connection is closed and its open leases end `interrupted` (R6/T10). The k8s pool's system row
//! (Fáze 9, `kind: k8s`) is listed too; the environment configures it, so it cannot be renamed or
//! relabelled, and no daemon may take its name. Revoking it stops the pool (its Jobs deleted)
//! until it is deleted; a deleted one comes back at the next start.

use std::collections::BTreeSet;

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::authz;
use crate::model::TagKind;
use crate::model::{Runner, Scope, ScopeKind};
use crate::server::state::AppState;

use super::access;
use super::list_page::{Listed, page_tagged};
use super::list_query::{ListQuery, Page};
use super::object_tags::Tagged;
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/runners", get(list).post(create))
        .route("/runners/{id}", put(update).delete(remove))
        .route("/runners/{id}/revoke", post(revoke))
}

#[derive(Debug, Serialize)]
pub struct RunnerView {
    pub(crate) id: Uuid,
    pub(crate) name: String,
    /// `daemon` or `k8s` (the pool, Fáze 9).
    pub(crate) kind: &'static str,
    pub(crate) scope: ScopeKind,
    pub(crate) owner_id: Option<Uuid>,
    pub(crate) labels: BTreeSet<String>,
    pub(crate) online: bool,
    pub(crate) active_leases: usize,
    pub(crate) last_seen_at: Option<DateTime<Utc>>,
    pub(crate) runner_version: Option<String>,
    pub(crate) hostname: Option<String>,
    pub(crate) token_expires_at: Option<DateTime<Utc>>,
    pub(crate) revoked: bool,
    /// Only for its manager or an `admin`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) token_prefix: Option<String>,
}

fn view(state: &AppState, caller: &Caller, r: Runner) -> RunnerView {
    let (online, active_leases) = state.hub.status(r.id);
    let hello = |k: &str| {
        r.last_hello
            .as_ref()
            .and_then(|h| h.get(k))
            .and_then(|v| v.as_str())
            .map(str::to_owned)
    };
    RunnerView {
        id: r.id,
        name: r.name.clone(),
        kind: if r.k8s { "k8s" } else { "daemon" },
        scope: r.scope.kind(),
        owner_id: r.scope.owner_id(),
        labels: r.labels.clone(),
        online,
        active_leases,
        last_seen_at: r.last_seen_at,
        runner_version: hello("runner_version"),
        hostname: hello("hostname"),
        token_expires_at: r.token_expires_at,
        revoked: r.revoked_at.is_some(),
        token_prefix: authz::sees_token_prefix(&caller.principal, &r.scope)
            .then(|| r.token_prefix.clone()),
    }
}

fn check(name: &str, labels: &BTreeSet<String>) -> Result<(), ApiError> {
    let mut errors = crate::model::runner::check_labels(labels);
    if name.parse::<crate::model::Slug>().is_err() {
        errors.push(format!("name {name:?} must be a slug ([a-z0-9-])"));
    }
    if name == crate::model::runner::K8S_POOL_NAME {
        errors.push(format!("name {name:?} is the k8s pool's"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(ApiError::Unprocessable(errors))
    }
}

pub(crate) async fn list_visible(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
) -> Result<Page<Tagged<RunnerView>>, ApiError> {
    let mut out = Vec::new();
    for scope in access::visible_scopes(state, caller, q.scope_kind()).await? {
        if authz::can_read_runner(&caller.principal, &scope).is_err() {
            continue;
        }
        let runners = state
            .stores()
            .runner()
            .list(scope)
            .await
            .map_err(ApiError::from_store)?;
        out.extend(runners.into_iter().map(|r| view(state, caller, r)));
    }
    page_tagged(state, TagKind::Runner, q, out, |v| v.id.to_string()).await
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<Tagged<RunnerView>>>, ApiError> {
    let q = ListQuery::from_raw(&RunnerView::SPEC, raw.as_deref())?;
    Ok(Json(list_visible(&state, &caller, &q).await?))
}

#[derive(Debug, Deserialize)]
struct RunnerCreate {
    name: String,
    #[serde(default)]
    scope: ScopeKind,
    #[serde(default)]
    labels: BTreeSet<String>,
}

/// No `Debug`: it carries the runner's plaintext token, which must reach only the response (#61).
#[derive(Serialize)]
struct Registered {
    runner: RunnerView,
    /// Shown once; never stored readable.
    token: String,
    /// How to start the daemon with it.
    command: String,
}

async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<RunnerCreate>,
) -> Result<(StatusCode, Json<Registered>), ApiError> {
    let personal_on = state.cfg.runners.personal;
    let scope = match body.scope {
        ScopeKind::Space => Scope::Space,
        ScopeKind::Personal => {
            if !personal_on {
                return Err(ApiError::Unprocessable(vec![
                    "personal_runners_disabled: personal runners are turned off \
                     (SY_PERSONAL_RUNNERS)"
                        .into(),
                ]));
            }
            caller
                .principal
                .personal_scope()
                .ok_or_else(|| ApiError::Forbidden("no personal space".into()))?
        }
    };
    authz::can_manage_runner(&caller.principal, &scope, personal_on)
        .map_err(|_| ApiError::Forbidden("registering a space runner takes admin".into()))?;
    check(&body.name, &body.labels)?;
    let (runner, token) = state
        .stores()
        .runner()
        .create(
            &body.name,
            scope,
            &body.labels,
            caller.principal.user_id(),
            state.cfg.runners.token_ttl,
        )
        .await
        .map_err(ApiError::from_store)?;
    let command = format!(
        "printf '%s\\n' '<token>' | install -D -m 600 /dev/stdin \
         ~/.config/switchyard-runner/token && switchyard-runner daemon --server {}",
        state.cfg.base_url
    );
    Ok((
        StatusCode::CREATED,
        Json(Registered {
            runner: view(&state, &caller, runner),
            token,
            command,
        }),
    ))
}

/// The runner `id`, if the caller may manage it; anything else is `404`.
async fn managed(state: &AppState, caller: &Caller, id: Uuid) -> Result<Runner, ApiError> {
    let not_found = || ApiError::NotFound(format!("runner {id} not found"));
    let runner = state
        .stores()
        .runner()
        .get(id)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(not_found)?;
    authz::can_manage_runner(&caller.principal, &runner.scope, state.cfg.runners.personal)
        .map_err(|_| not_found())?;
    Ok(runner)
}

#[derive(Debug, Deserialize)]
struct RunnerUpdate {
    name: String,
    #[serde(default)]
    labels: BTreeSet<String>,
}

async fn update(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<Uuid>,
    Json(body): Json<RunnerUpdate>,
) -> Result<Json<RunnerView>, ApiError> {
    if managed(&state, &caller, id).await?.k8s {
        return Err(ApiError::Unprocessable(vec![
            "the k8s pool is configured by the environment (SY_K8S_*): it is not renamed or \
             relabelled"
                .into(),
        ]));
    }
    check(&body.name, &body.labels)?;
    let store = state.stores().runner();
    store
        .update(id, &body.name, &body.labels)
        .await
        .map_err(ApiError::from_store)?;
    state.hub.update(id, &body.name, &body.labels);
    let runner = store
        .get(id)
        .await
        .map_err(ApiError::from_store)?
        .ok_or(ApiError::Internal)?;
    Ok(Json(view(&state, &caller, runner)))
}

async fn revoke(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    managed(&state, &caller, id).await?;
    state
        .stores()
        .runner()
        .revoke(id)
        .await
        .map_err(ApiError::from_store)?;
    crate::server::runners::supervisor::end_runner(&state, id).await;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    managed(&state, &caller, id).await?;
    let store = state.stores().runner();
    store.revoke(id).await.map_err(ApiError::from_store)?;
    crate::server::runners::supervisor::end_runner(&state, id).await;
    store.delete(id).await.map_err(ApiError::from_store)?;
    Ok(StatusCode::NO_CONTENT)
}
