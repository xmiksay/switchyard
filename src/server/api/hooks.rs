//! `GET/POST /api/hooks`, `GET/PUT/DELETE /api/hooks/{slug}`, `PUT /api/hooks/{slug}/secret`
//! (roadmap Fáze 3). Session only, like every `/api` route. A hook's secret is write-only: set
//! with the hook or through `/secret`, never in a view (`has_secret`, I4). Not versioned — a
//! space hook is `admin`'s and changes at once; an enabled hook must check (`422`) and have a
//! secret.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, put};
use axum::{Json, Router};
use sea_orm::TransactionTrait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{HookDef, HookLimits, ScopeKind, TriggerKind, Verify};
use crate::secret::Secret;
use crate::server::state::AppState;
use crate::store::HookWrite;

use super::access::ScopeQuery;
use super::triggers::{self, Proposed, TriggerHead};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/hooks", get(list).post(create))
        .route("/hooks/{slug}", get(get_one).put(update).delete(remove))
        .route("/hooks/{slug}/secret", put(set_secret))
        .merge(super::hook_deliveries::router())
}

#[derive(Debug, Deserialize)]
pub struct HookBody {
    #[serde(default)]
    slug: Option<String>,
    #[serde(default)]
    scope: ScopeKind,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    script: Option<String>,
    verify: Verify,
    #[serde(default)]
    limits: HookLimits,
    #[serde(default)]
    enabled: bool,
    /// Write-only.
    #[serde(default)]
    secret: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct HookView {
    #[serde(flatten)]
    head: TriggerHead,
    verify: Verify,
    limits: HookLimits,
    has_secret: bool,
    /// Where senders deliver.
    url: String,
}

fn view(state: &AppState, h: &HookDef) -> HookView {
    HookView {
        head: triggers::head(
            &h.slug,
            h.scope,
            &h.description,
            &h.target,
            h.enabled,
            &h.problems,
            h.created_at,
            h.updated_at,
        ),
        verify: h.verify.clone(),
        limits: h.limits,
        has_secret: h.has_secret,
        url: format!(
            "{}/hooks/{}",
            state.cfg.base_url.trim_end_matches('/'),
            h.slug.as_str()
        ),
    }
}

/// The hook `slug`, if `caller` may read its definition.
pub(crate) async fn readable(
    state: &AppState,
    caller: &Caller,
    slug: &str,
) -> Result<HookDef, ApiError> {
    let parsed = triggers::parse_slug(slug).map_err(|_| triggers::not_found(slug))?;
    let hook = state
        .stores()
        .hook()
        .get(&parsed)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| triggers::not_found(slug))?;
    triggers::read(caller, &hook.scope, slug)?;
    Ok(hook)
}

/// The hook `slug`, if `caller` may change it.
pub(crate) async fn managed(
    state: &AppState,
    caller: &Caller,
    slug: &str,
) -> Result<HookDef, ApiError> {
    let hook = readable(state, caller, slug).await?;
    triggers::manage(caller, &hook.scope, slug)?;
    Ok(hook)
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    Query(q): Query<ScopeQuery>,
) -> Result<Json<Vec<HookView>>, ApiError> {
    let mut out = Vec::new();
    for scope in triggers::scopes(&state, &caller, q.scope).await? {
        let hooks = state
            .stores()
            .hook()
            .list(scope)
            .await
            .map_err(ApiError::from_store)?;
        out.extend(hooks.iter().map(|h| view(&state, h)));
    }
    Ok(Json(out))
}

async fn get_one(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<HookView>, ApiError> {
    let hook = readable(&state, &caller, &slug).await?;
    Ok(Json(view(&state, &hook)))
}

fn validated(body: &HookBody) -> Result<(Verify, HookLimits), ApiError> {
    let verify = body
        .verify
        .clone()
        .normalize()
        .map_err(ApiError::Validation)?;
    let problems = body.limits.problems();
    if !problems.is_empty() {
        return Err(ApiError::Validation(problems));
    }
    Ok((verify, body.limits))
}

fn secret_of(body: &HookBody) -> Result<Option<Secret>, ApiError> {
    match body.secret.as_deref() {
        None => Ok(None),
        Some("") => Err(ApiError::BadRequest("the secret may not be empty".into())),
        Some(s) => Ok(Some(Secret::from_raw(s.to_owned()))),
    }
}

async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<HookBody>,
) -> Result<(StatusCode, Json<HookView>), ApiError> {
    let scope = triggers::create_scope(&caller, body.scope)?;
    let slug = triggers::parse_slug(body.slug.as_deref().unwrap_or_default())?;
    let (verify, limits) = validated(&body)?;
    let secret = secret_of(&body)?;
    let target = triggers::target(&state, &scope, body.script.as_deref()).await?;
    let problems = triggers::check(
        &state,
        &caller,
        Proposed {
            kind: TriggerKind::Hook,
            scope: &scope,
            id: None,
            target: target.as_ref(),
            args: &Value::Null,
            enabled: body.enabled,
        },
    )
    .await?;
    if body.enabled && secret.is_none() {
        return Err(ApiError::Unprocessable(vec![
            "a hook cannot be enabled without a secret".into(),
        ]));
    }
    let mut write = HookWrite {
        description: body.description.clone(),
        script: target.map(|t| t.script),
        verify,
        limits,
        enabled: false,
    };
    // One transaction: a failing later step must not leave a disabled hook holding the slug.
    let stores = state.stores();
    let txn = stores.db().begin().await.map_err(txn_err)?;
    let hooks = stores.in_txn(&txn).hook();
    let created = hooks
        .create(&slug, scope, &write, Some(caller.id()))
        .await
        .map_err(ApiError::from_store)?;
    if let Some(secret) = &secret {
        hooks
            .set_secret(created.id, secret)
            .await
            .map_err(ApiError::from_store)?;
    }
    // Enabled only once the secret is there (`ck_hooks_enabled`).
    if body.enabled {
        write.enabled = true;
        hooks
            .update(created.id, &write)
            .await
            .map_err(ApiError::from_store)?;
    }
    hooks
        .set_problems(created.id, &problems)
        .await
        .map_err(ApiError::from_store)?;
    txn.commit().await.map_err(txn_err)?;
    let hook = readable(&state, &caller, slug.as_str()).await?;
    Ok((StatusCode::CREATED, Json(view(&state, &hook))))
}

async fn update(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<HookBody>,
) -> Result<Json<HookView>, ApiError> {
    let hook = managed(&state, &caller, &slug).await?;
    let (verify, limits) = validated(&body)?;
    let secret = secret_of(&body)?;
    let target = triggers::target(&state, &hook.scope, body.script.as_deref()).await?;
    let problems = triggers::check(
        &state,
        &caller,
        Proposed {
            kind: TriggerKind::Hook,
            scope: &hook.scope,
            id: Some(hook.id),
            target: target.as_ref(),
            args: &Value::Null,
            enabled: body.enabled,
        },
    )
    .await?;
    if body.enabled && secret.is_none() && !hook.has_secret {
        return Err(ApiError::Unprocessable(vec![
            "a hook cannot be enabled without a secret".into(),
        ]));
    }
    // One transaction: a new secret never lands without the rest of the change.
    let stores = state.stores();
    let txn = stores.db().begin().await.map_err(txn_err)?;
    let hooks = stores.in_txn(&txn).hook();
    if let Some(secret) = &secret {
        hooks
            .set_secret(hook.id, secret)
            .await
            .map_err(ApiError::from_store)?;
    }
    let write = HookWrite {
        description: body.description.clone(),
        script: target.map(|t| t.script),
        verify,
        limits,
        enabled: body.enabled,
    };
    hooks
        .update(hook.id, &write)
        .await
        .map_err(ApiError::from_store)?;
    hooks
        .set_problems(hook.id, &problems)
        .await
        .map_err(ApiError::from_store)?;
    txn.commit().await.map_err(txn_err)?;
    let hook = readable(&state, &caller, &slug).await?;
    Ok(Json(view(&state, &hook)))
}

fn txn_err(e: sea_orm::DbErr) -> ApiError {
    ApiError::from_store(crate::store::db_err("hooks::txn")(e))
}

#[derive(Debug, Deserialize)]
pub struct SecretBody {
    secret: String,
}

async fn set_secret(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<SecretBody>,
) -> Result<StatusCode, ApiError> {
    let hook = managed(&state, &caller, &slug).await?;
    if body.secret.is_empty() {
        return Err(ApiError::BadRequest("the secret may not be empty".into()));
    }
    state
        .stores()
        .hook()
        .set_secret(hook.id, &Secret::from_raw(body.secret))
        .await
        .map_err(ApiError::from_store)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<StatusCode, ApiError> {
    let hook = managed(&state, &caller, &slug).await?;
    state
        .stores()
        .hook()
        .delete(hook.id)
        .await
        .map_err(ApiError::from_store)?;
    Ok(StatusCode::NO_CONTENT)
}
