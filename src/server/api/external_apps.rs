//! `GET/POST/PUT/DELETE /api/external_apps[/{slug}]` — OIDC client registrations for `app`
//! authorizations (identity §3). Session only, like every `/api/*` route; the MCP control plane
//! can neither create nor change one (I4, I5). The client secret is write-only: a view reports
//! `has_client_secret`, and an update without `client_secret` keeps the stored one.
//!
//! External apps are **space-only** (Fáze H) and admin-only (identity §7); they change as drafts
//! (`space_bindings`). A personal one is refused with `403`, and the database refuses it too
//! (`ck_external_apps_space_only`).

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::model::TagKind;
use crate::model::{ClientAuth, ExternalApp, Scope, ScopeKind, Slug};
use crate::secret::Secret;
use crate::server::state::AppState;

use super::access::{self, Kind, ScopeView};
use super::convert::parse_url;
use super::list_page::{Listed, page_tagged};
use super::list_query::{ListQuery, Page};
use super::object_tags::{Tagged, tag_one};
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
    pub client_secret: Option<Secret>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExternalAppCreate {
    pub slug: String,
    /// Only `space`; there is no personal external app.
    #[serde(default = "space")]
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

pub(crate) fn to_view(app: &ExternalApp) -> ExternalAppView {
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

pub(crate) fn from_body(
    scope: Scope,
    slug: Slug,
    body: ExternalAppBody,
) -> Result<ExternalApp, ApiError> {
    Ok(ExternalApp {
        scope,
        slug,
        issuer: parse_url(&body.issuer).map_err(ApiError::BadRequest)?,
        client_id: body.client_id,
        client_auth: match body.client_auth {
            ClientAuthDto::Secret => ClientAuth::Secret,
            ClientAuthDto::Federated => ClientAuth::Federated,
        },
        client_secret: body.client_secret.filter(|s| !s.is_empty()),
    })
}

fn space() -> ScopeKind {
    ScopeKind::Space
}

pub(crate) async fn list_visible(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
) -> Result<Page<Tagged<ExternalAppView>>, ApiError> {
    // Space-only: whoever cannot read the space sees an empty list.
    let apps = if crate::authz::can_read(&caller.principal, &Scope::Space) {
        super::space_bindings::list_external_apps(state).await?
    } else {
        Vec::new()
    };
    page_tagged(state, TagKind::ExternalApp, q, apps, |v| v.slug.clone()).await
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<Tagged<ExternalAppView>>>, ApiError> {
    let q = ListQuery::from_raw(&ExternalAppView::SPEC, raw.as_deref())?;
    Ok(Json(list_visible(&state, &caller, &q).await?))
}

async fn get_one(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<Tagged<ExternalAppView>>, ApiError> {
    let Json(view) = get_one_view(State(state.clone()), caller, Path(slug.clone())).await?;
    Ok(Json(
        tag_one(&state, TagKind::ExternalApp, view, &slug).await?,
    ))
}

async fn get_one_view(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<ExternalAppView>, ApiError> {
    access::readable(&state, &caller, Kind::ExternalApp, &slug).await?;
    Ok(Json(
        super::space_bindings::get_external_app(&state, &slug).await?,
    ))
}

async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<ExternalAppCreate>,
) -> Result<(StatusCode, Json<ExternalAppView>), ApiError> {
    access::create_scope(&caller, Kind::ExternalApp, body.scope)?;
    let view = super::space_bindings::put_external_app(&state, &caller, &body.slug, body.def, true)
        .await?;
    Ok((StatusCode::CREATED, Json(view)))
}

async fn update(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<ExternalAppBody>,
) -> Result<Json<ExternalAppView>, ApiError> {
    access::writable(&state, &caller, Kind::ExternalApp, &slug).await?;
    Ok(Json(
        super::space_bindings::put_external_app(&state, &caller, &slug, body, false).await?,
    ))
}

async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<StatusCode, ApiError> {
    access::writable(&state, &caller, Kind::ExternalApp, &slug).await?;
    super::space_bindings::delete(
        &state,
        &caller,
        crate::model::ObjectKind::ExternalApp,
        &slug,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_app_body_debug_never_prints_the_client_secret() {
        let body: ExternalAppBody = serde_json::from_value(serde_json::json!({
            "issuer": "https://idp.example.com",
            "client_id": "app-1",
            "client_secret": "client-secret-plain",
        }))
        .expect("body");
        assert!(body.client_secret.is_some());
        assert!(!format!("{body:?}").contains("client-secret-plain"));
    }
}
