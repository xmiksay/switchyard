//! `GET/POST /api/hooks`, `GET/PUT/DELETE /api/hooks/{slug}`, `PUT /api/hooks/{slug}/secret`
//! (roadmap Fáze 3). Session only, like every `/api` route. A hook's secret is write-only: set
//! with the hook or through `/secret`, never in a view (`has_secret`, I4). Not versioned and
//! space-only — a hook is `admin`'s and changes at once; an enabled hook must check (`422`) and
//! have a secret.

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::TagKind;
use crate::model::{HookDef, HookLimits, TriggerKind, Verify};
use crate::secret::Secret;
use crate::server::state::AppState;
use crate::store::HookWrite;

use super::list_page::{Listed, page_tagged};
use super::list_query::{ListQuery, Page};
use super::object_tags::{Tagged, tag_one};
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
    secret: Option<Secret>,
}

#[derive(Debug, Serialize)]
pub struct HookView {
    #[serde(flatten)]
    pub(crate) head: TriggerHead,
    pub(crate) verify: Verify,
    pub(crate) limits: HookLimits,
    pub(crate) has_secret: bool,
    /// Where senders deliver.
    pub(crate) url: String,
}

fn view(state: &AppState, h: &HookDef) -> HookView {
    HookView {
        head: triggers::head(
            &h.slug,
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
    triggers::read(caller, slug)?;
    Ok(hook)
}

/// The hook `slug`, if `caller` may change it.
pub(crate) async fn managed(
    state: &AppState,
    caller: &Caller,
    slug: &str,
) -> Result<HookDef, ApiError> {
    let hook = readable(state, caller, slug).await?;
    triggers::manage(caller, slug)?;
    Ok(hook)
}

pub(crate) async fn list_visible(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
) -> Result<Page<Tagged<HookView>>, ApiError> {
    triggers::read(caller, "")?;
    let hooks = state
        .stores()
        .hook()
        .all()
        .await
        .map_err(ApiError::from_store)?;
    let views = hooks.iter().map(|h| view(state, h)).collect();
    page_tagged(state, TagKind::Hook, q, views, |v| v.head.slug.clone()).await
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<Tagged<HookView>>>, ApiError> {
    let q = ListQuery::from_raw(&HookView::SPEC, raw.as_deref())?;
    Ok(Json(list_visible(&state, &caller, &q).await?))
}

async fn get_one(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<Tagged<HookView>>, ApiError> {
    let Json(view) = get_one_view(State(state.clone()), caller, Path(slug.clone())).await?;
    Ok(Json(tag_one(&state, TagKind::Hook, view, &slug).await?))
}

async fn get_one_view(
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
    match &body.secret {
        Some(s) if s.is_empty() => Err(ApiError::BadRequest("the secret may not be empty".into())),
        other => Ok(other.clone()),
    }
}

async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<HookBody>,
) -> Result<(StatusCode, Json<HookView>), ApiError> {
    triggers::manage(&caller, "")?;
    let slug = triggers::parse_slug(body.slug.as_deref().unwrap_or_default())?;
    let (verify, limits) = validated(&body)?;
    let secret = secret_of(&body)?;
    let target = triggers::target(&state, body.script.as_deref()).await?;
    let problems = triggers::check(
        &state,
        Proposed {
            kind: TriggerKind::Hook,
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
    let write = HookWrite {
        description: body.description.clone(),
        script: target.map(|t| t.script),
        verify,
        limits,
        enabled: body.enabled,
    };
    state
        .stores()
        .hook()
        .create_with(&slug, &write, secret.as_ref(), &problems, Some(caller.id()))
        .await
        .map_err(ApiError::from_store)?;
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
    let target = triggers::target(&state, body.script.as_deref()).await?;
    let problems = triggers::check(
        &state,
        Proposed {
            kind: TriggerKind::Hook,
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
    let write = HookWrite {
        description: body.description.clone(),
        script: target.map(|t| t.script),
        verify,
        limits,
        enabled: body.enabled,
    };
    state
        .stores()
        .hook()
        .update_with(hook.id, &write, secret.as_ref(), &problems)
        .await
        .map_err(ApiError::from_store)?;
    let hook = readable(&state, &caller, &slug).await?;
    Ok(Json(view(&state, &hook)))
}

#[derive(Debug, Deserialize)]
pub struct SecretBody {
    secret: Secret,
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
        .set_secret(hook.id, &body.secret)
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hook_body_debug_never_prints_the_secret() {
        let body: HookBody = serde_json::from_value(json!({
            "verify": {"preset": "token", "header": "x-token"},
            "secret": "hook-secret-plain",
        }))
        .expect("body");
        assert!(secret_of(&body).expect("non-empty").is_some());
        assert!(!format!("{body:?}").contains("hook-secret-plain"));
    }

    #[test]
    fn secret_body_debug_never_prints_the_secret() {
        let body: SecretBody =
            serde_json::from_value(json!({"secret": "hook-secret-plain"})).expect("body");
        assert!(!format!("{body:?}").contains("hook-secret-plain"));
    }
}
