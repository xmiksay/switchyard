//! `GET/POST/PUT/DELETE /api/external_apps[/{slug}]` — OIDC client registrations for `app`
//! authorizations (identity §3). Session only, like every `/api/*` route; the MCP control plane
//! can neither create nor change one (I4, I5). The client secret is write-only: a view reports
//! `has_client_secret`, and an update without `client_secret` keeps the stored one.
//!
//! Space apps are admin-only (the space write rule, and identity §7 beyond 2c); `federated`
//! client auth is a space-only setting.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::model::{ClientAuth, ExternalApp, Scope, ScopeKind, Slug};
use crate::secret::Secret;
use crate::server::state::AppState;

use super::access::{self, Kind, ScopeQuery, ScopeView};
use super::convert::{parse_slug, parse_url};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/external_apps", get(list).post(create))
        .route(
            "/external_apps/{slug}",
            get(get_one).put(update).delete(remove),
        )
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientAuthDto {
    #[default]
    Secret,
    Federated,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalAppBody {
    pub issuer: String,
    pub client_id: String,
    #[serde(default)]
    pub client_auth: ClientAuthDto,
    /// Write-only. Absent (or empty) keeps the stored secret on update.
    #[serde(default)]
    pub client_secret: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExternalAppCreate {
    pub slug: String,
    #[serde(default)]
    pub scope: ScopeKind,
    #[serde(flatten)]
    pub def: ExternalAppBody,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExternalAppView {
    pub slug: String,
    #[serde(flatten)]
    pub scope: ScopeView,
    pub kind: &'static str,
    pub issuer: String,
    pub client_id: String,
    pub client_auth: ClientAuthDto,
    pub has_client_secret: bool,
}

fn to_view(app: &ExternalApp) -> ExternalAppView {
    ExternalAppView {
        slug: app.slug.as_str().to_owned(),
        scope: app.scope.into(),
        kind: "oidc",
        issuer: app.issuer.as_str().trim_end_matches('/').to_owned(),
        client_id: app.client_id.clone(),
        client_auth: match app.client_auth {
            ClientAuth::Secret => ClientAuthDto::Secret,
            ClientAuth::Federated => ClientAuthDto::Federated,
        },
        has_client_secret: app.client_secret.is_some(),
    }
}

fn from_body(scope: Scope, slug: Slug, body: ExternalAppBody) -> Result<ExternalApp, ApiError> {
    Ok(ExternalApp {
        scope,
        slug,
        issuer: parse_url(&body.issuer).map_err(ApiError::BadRequest)?,
        client_id: body.client_id,
        client_auth: match body.client_auth {
            ClientAuthDto::Secret => ClientAuth::Secret,
            ClientAuthDto::Federated => ClientAuth::Federated,
        },
        client_secret: body
            .client_secret
            .filter(|s| !s.is_empty())
            .map(Secret::from_raw),
    })
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    Query(q): Query<ScopeQuery>,
) -> Result<Json<Vec<ExternalAppView>>, ApiError> {
    let mut out = Vec::new();
    for scope in access::visible_scopes(&state, &caller, q.scope).await? {
        let apps = state
            .stores()
            .external_app()
            .list(scope)
            .await
            .map_err(ApiError::from_store)?;
        out.extend(apps.iter().map(to_view));
    }
    Ok(Json(out))
}

async fn get_one(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<ExternalAppView>, ApiError> {
    let scope = access::readable(&state, &caller, Kind::ExternalApp, &slug).await?;
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    let app = state
        .stores()
        .external_app()
        .get(scope, &parsed)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| ApiError::NotFound(format!("external app {slug:?} not found")))?;
    Ok(Json(to_view(&app)))
}

async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<ExternalAppCreate>,
) -> Result<(StatusCode, Json<ExternalAppView>), ApiError> {
    let scope = access::create_scope(&caller, Kind::ExternalApp, body.scope)?;
    let slug = parse_slug(&body.slug).map_err(ApiError::BadRequest)?;
    let app = from_body(scope, slug, body.def)?;
    state
        .stores()
        .external_app()
        .create(&app)
        .await
        .map_err(ApiError::from_store)?;
    Ok((StatusCode::CREATED, Json(to_view(&app))))
}

async fn update(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<ExternalAppBody>,
) -> Result<Json<ExternalAppView>, ApiError> {
    let scope = access::writable(&state, &caller, Kind::ExternalApp, &slug).await?;
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    let app = from_body(scope, parsed.clone(), body)?;
    let stores = state.stores();
    stores
        .external_app()
        .update(&app)
        .await
        .map_err(ApiError::from_store)?;
    // Tokens minted with the old secret or issuer must not outlive the change.
    state.tokens.clear();
    let stored = stores
        .external_app()
        .get(scope, &parsed)
        .await
        .map_err(ApiError::from_store)?
        .ok_or(ApiError::Internal)?;
    Ok(Json(to_view(&stored)))
}

async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<StatusCode, ApiError> {
    let scope = access::writable(&state, &caller, Kind::ExternalApp, &slug).await?;
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    state
        .stores()
        .external_app()
        .delete(scope, &parsed)
        .await
        .map_err(ApiError::from_store)?;
    state.tokens.clear();
    Ok(StatusCode::NO_CONTENT)
}
