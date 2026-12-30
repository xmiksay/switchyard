//! `GET/POST/PUT/DELETE /api/authorizations[/{slug}]`, `POST /api/authorizations/{slug}/revoke`
//! — how an instance obtains its token (identity §3): `delegated` (OBO / token exchange over the
//! built-in `login` app), `app` (client credentials of an external app) or `token` (a stored
//! value). Session only; the MCP control plane only reads them (I4, I5).
//!
//! The `token` credential is write-only: a view reports `has_credential`, `status` and
//! `expires_at`. `oauth` and `runner_login` are reserved kinds (roadmap 2b R2b/O4) and refused.
//! Space authorizations are admin-only and change as drafts (`space_bindings`; the credential and
//! expiry of an approved one change at once). Any change purges the tokens minted for it.

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::model::TagKind;
use crate::model::{
    Authorization, AuthorizationKind, DelegatedFlow, LOGIN_APP, Scope, ScopeKind, Slug,
};
use crate::secret::Secret;
use crate::server::state::AppState;

use super::access::{self, Kind, ScopeView};
use super::convert::parse_slug;
use super::list_page::{Listed, page_tagged};
use super::list_query::{ListQuery, Page};
use super::object_tags::{Tagged, tag_one};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/authorizations", get(list).post(create))
        .route(
            "/authorizations/{slug}",
            get(get_one).put(update).delete(remove),
        )
        .route("/authorizations/{slug}/revoke", post(revoke))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorizationBody {
    /// `delegated` | `app` | `token` (`oauth`, `runner_login` are reserved).
    pub kind: String,
    /// `obo` | `token_exchange` for `delegated`; `client_credentials` for `app`.
    #[serde(default)]
    pub flow: Option<String>,
    /// The external app of an `app` authorization (`login` for `delegated` is implied).
    #[serde(default)]
    pub app: Option<String>,
    /// The `token` value. Write-only; absent (or empty) keeps the stored one on update.
    #[serde(default)]
    pub credential: Option<Secret>,
    #[serde(default = "default_header")]
    pub header_name: String,
    #[serde(default = "default_template")]
    pub value_template: String,
    /// `header` (default) | `path_prefix` (`token` only, Rozhodnutí 5/O3).
    #[serde(default)]
    pub placement: Option<String>,
    #[serde(default)]
    pub expires_at: Option<DateTime<Utc>>,
}

fn default_header() -> String {
    "Authorization".to_owned()
}

fn default_template() -> String {
    "Bearer {token}".to_owned()
}

#[derive(Debug, Clone, Deserialize)]
pub struct AuthorizationCreate {
    pub slug: String,
    #[serde(default)]
    pub scope: ScopeKind,
    #[serde(flatten)]
    pub def: AuthorizationBody,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuthorizationView {
    pub slug: String,
    #[serde(flatten)]
    pub scope: ScopeView,
    pub kind: &'static str,
    pub flow: Option<&'static str>,
    pub app: Option<String>,
    pub header_name: String,
    pub value_template: String,
    pub placement: &'static str,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    /// `active` | `expired` | `revoked`.
    pub status: &'static str,
    pub has_credential: bool,
}

pub(crate) fn to_view(a: &Authorization) -> AuthorizationView {
    let (kind, flow, app) = match &a.kind {
        AuthorizationKind::Delegated(flow) => {
            ("delegated", Some(flow.as_str()), Some(LOGIN_APP.to_owned()))
        }
        AuthorizationKind::App { app } => (
            "app",
            Some("client_credentials"),
            Some(app.as_str().to_owned()),
        ),
        AuthorizationKind::Token => ("token", None, None),
    };
    AuthorizationView {
        slug: a.slug.as_str().to_owned(),
        scope: a.scope.into(),
        kind,
        flow,
        app,
        header_name: a.header_name.clone(),
        value_template: a.value_template.clone(),
        placement: a.placement.as_str(),
        expires_at: a.expires_at,
        revoked_at: a.revoked_at,
        status: a.status(Utc::now()).as_str(),
        has_credential: a.credential.is_some(),
    }
}

fn kind_from_body(body: &AuthorizationBody) -> Result<AuthorizationKind, ApiError> {
    let bad = |m: &str| ApiError::BadRequest(m.to_owned());
    match (body.kind.as_str(), body.flow.as_deref()) {
        ("delegated", Some("obo")) => Ok(AuthorizationKind::Delegated(DelegatedFlow::Obo)),
        ("delegated", Some("token_exchange")) => {
            Ok(AuthorizationKind::Delegated(DelegatedFlow::TokenExchange))
        }
        ("delegated", _) => Err(bad(
            "a delegated authorization takes flow obo or token_exchange",
        )),
        ("app", None | Some("client_credentials")) => {
            let app = body
                .app
                .as_deref()
                .ok_or_else(|| bad("an app authorization names its external app"))?;
            Ok(AuthorizationKind::App {
                app: parse_slug(app).map_err(ApiError::BadRequest)?,
            })
        }
        ("app", _) => Err(bad(
            "an app authorization supports only flow client_credentials",
        )),
        ("token", None) => Ok(AuthorizationKind::Token),
        ("token", Some(_)) => Err(bad("a token authorization has no flow")),
        ("oauth" | "runner_login", _) => Err(bad(
            "authorization kinds oauth and runner_login are not supported yet",
        )),
        _ => Err(bad("kind must be delegated, app or token")),
    }
}

pub(crate) fn from_body(
    scope: Scope,
    slug: Slug,
    body: AuthorizationBody,
) -> Result<Authorization, ApiError> {
    let kind = kind_from_body(&body)?;
    // Fáze H: an `app` authorization needs an external app of its own scope, and those are
    // space-only (`ck_authorizations_space_kinds`).
    if matches!(kind, AuthorizationKind::App { .. }) && !scope.is_space() {
        return Err(ApiError::Forbidden(
            "app authorizations are space-only".into(),
        ));
    }
    if matches!(kind, AuthorizationKind::Delegated(_))
        && body.app.as_deref().is_some_and(|a| a != LOGIN_APP)
    {
        return Err(ApiError::BadRequest(format!(
            "a delegated authorization always uses the built-in {LOGIN_APP:?} app"
        )));
    }
    let placement = match body.placement.as_deref() {
        None => crate::model::CredentialPlacement::Header,
        Some(p) => crate::model::CredentialPlacement::parse(p).ok_or_else(|| {
            ApiError::BadRequest("placement must be header or path_prefix".into())
        })?,
    };
    Ok(Authorization {
        scope,
        slug,
        kind,
        placement,
        credential: body.credential.filter(|c| !c.is_empty()),
        header_name: body.header_name,
        value_template: body.value_template,
        expires_at: body.expires_at,
        revoked_at: None,
    })
}

pub(crate) async fn list_visible(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
) -> Result<Page<Tagged<AuthorizationView>>, ApiError> {
    let mut out = Vec::new();
    for scope in access::visible_scopes(state, caller, q.scope_kind()).await? {
        if scope.is_space() {
            out.extend(super::space_bindings::list_authorizations(state).await?);
            continue;
        }
        let items = state
            .stores()
            .authorization()
            .list(scope)
            .await
            .map_err(ApiError::from_store)?;
        out.extend(items.iter().map(to_view));
    }
    page_tagged(state, TagKind::Authorization, q, out, |v| v.slug.clone()).await
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<Tagged<AuthorizationView>>>, ApiError> {
    let q = ListQuery::from_raw(&AuthorizationView::SPEC, raw.as_deref())?;
    Ok(Json(list_visible(&state, &caller, &q).await?))
}

async fn get_one(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<Tagged<AuthorizationView>>, ApiError> {
    let Json(view) = get_one_view(State(state.clone()), caller, Path(slug.clone())).await?;
    Ok(Json(
        tag_one(&state, TagKind::Authorization, view, &slug).await?,
    ))
}

async fn load(state: &AppState, scope: Scope, slug: &str) -> Result<Authorization, ApiError> {
    let parsed = parse_slug(slug).map_err(ApiError::BadRequest)?;
    state
        .stores()
        .authorization()
        .get(scope, &parsed)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| ApiError::NotFound(format!("authorization {slug:?} not found")))
}

async fn get_one_view(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<AuthorizationView>, ApiError> {
    let scope = access::readable(&state, &caller, Kind::Authorization, &slug).await?;
    if scope.is_space() {
        return Ok(Json(
            super::space_bindings::get_authorization(&state, &slug).await?,
        ));
    }
    Ok(Json(to_view(&load(&state, scope, &slug).await?)))
}

async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<AuthorizationCreate>,
) -> Result<(StatusCode, Json<AuthorizationView>), ApiError> {
    let scope = access::create_scope(&caller, Kind::Authorization, body.scope)?;
    if scope.is_space() {
        let view =
            super::space_bindings::put_authorization(&state, &caller, &body.slug, body.def, true)
                .await?;
        return Ok((StatusCode::CREATED, Json(view)));
    }
    let slug = parse_slug(&body.slug).map_err(ApiError::BadRequest)?;
    let auth = from_body(scope, slug, body.def)?;
    state
        .stores()
        .authorization()
        .create(&auth)
        .await
        .map_err(ApiError::from_store)?;
    Ok((StatusCode::CREATED, Json(to_view(&auth))))
}

async fn purge(state: &AppState, scope: Scope, slug: &Slug) {
    if let Ok(id) = state.stores().authorization().id_by_slug(scope, slug).await {
        state.tokens.purge_authorization(id);
    }
}

async fn update(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<AuthorizationBody>,
) -> Result<Json<AuthorizationView>, ApiError> {
    let scope = access::writable(&state, &caller, Kind::Authorization, &slug).await?;
    if scope.is_space() {
        return Ok(Json(
            super::space_bindings::put_authorization(&state, &caller, &slug, body, false).await?,
        ));
    }
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    // A revocation is final: the store's update never writes `revoked_at`.
    let auth = from_body(scope, parsed.clone(), body)?;
    state
        .stores()
        .authorization()
        .update(&auth)
        .await
        .map_err(ApiError::from_store)?;
    purge(&state, scope, &parsed).await;
    Ok(Json(to_view(&load(&state, scope, &slug).await?)))
}

async fn revoke(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<AuthorizationView>, ApiError> {
    let scope = access::writable(&state, &caller, Kind::Authorization, &slug).await?;
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    let id = state
        .stores()
        .authorization()
        .revoke(scope, &parsed)
        .await
        .map_err(ApiError::from_store)?;
    state.tokens.purge_authorization(id);
    Ok(Json(to_view(&load(&state, scope, &slug).await?)))
}

async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<StatusCode, ApiError> {
    let scope = access::writable(&state, &caller, Kind::Authorization, &slug).await?;
    if scope.is_space() {
        return super::space_bindings::delete(
            &state,
            &caller,
            crate::model::ObjectKind::Authorization,
            &slug,
        )
        .await;
    }
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    let id = state
        .stores()
        .authorization()
        .delete(scope, &parsed)
        .await
        .map_err(ApiError::from_store)?;
    state.tokens.purge_authorization(id);
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorization_body_debug_never_prints_the_credential() {
        let body: AuthorizationBody = serde_json::from_value(serde_json::json!({
            "kind": "token",
            "credential": "credential-plain",
        }))
        .expect("body");
        assert!(body.credential.is_some());
        assert!(!format!("{body:?}").contains("credential-plain"));
    }
}
