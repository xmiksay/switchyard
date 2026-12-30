//! `GET/POST/PUT/DELETE /api/services[/{slug}]`.

use crate::model::TagKind;
use crate::model::{Scope, ScopeKind, Service};
use crate::pack::PackService;
use crate::server::state::AppState;
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};

use super::access::{self, Kind};
use super::convert::{parse_slug, service_from_pack, service_to_pack};
use super::dto::{ServiceCreate, ServiceView};
use super::list_page::{Listed, page_tagged};
use super::list_query::{ListQuery, Page};
use super::object_tags::{Tagged, tag_one};
use super::validate_write::{PendingChange, validate_change};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/services", get(list).post(create))
        .route("/services/{slug}", get(get_one).put(update).delete(remove))
}

fn to_view(s: &Service) -> ServiceView {
    ServiceView {
        slug: s.slug.as_str().to_owned(),
        scope: s.scope.into(),
        def: service_to_pack(s),
    }
}

// The `_for_owner`/`_by_owner` functions below are the actual logic; the axum handlers
// following them are one-line extraction shims. `server::mcp::control::services` (the MCP
// control-plane tool surface) calls these same functions directly with the tool-calling
// token's own owner id — see this crate's module doc on reuse over duplication.

async fn list_for_owner(state: &AppState, scope: Scope) -> Result<Vec<ServiceView>, ApiError> {
    let services = state
        .stores()
        .service()
        .list(scope)
        .await
        .map_err(ApiError::from_store)?;
    Ok(services.iter().map(to_view).collect())
}

async fn get_by_owner(state: &AppState, scope: Scope, slug: &str) -> Result<ServiceView, ApiError> {
    let parsed = parse_slug(slug).map_err(ApiError::BadRequest)?;
    let svc = state
        .stores()
        .service()
        .get_by_slug(scope, &parsed)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| ApiError::NotFound(format!("service {slug:?} not found")))?;
    Ok(to_view(&svc))
}

async fn create_for_owner(
    state: &AppState,
    scope: Scope,
    slug: String,
    def: PackService,
) -> Result<ServiceView, ApiError> {
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    validate_change(
        &state.stores(),
        scope,
        PendingChange::UpsertService(slug, def.clone()),
    )
    .await
    .map_err(ApiError::Validation)?;
    let service = service_from_pack(scope, parsed, &def).map_err(ApiError::BadRequest)?;
    state
        .stores()
        .service()
        .create(&service)
        .await
        .map_err(ApiError::from_store)?;
    Ok(to_view(&service))
}

async fn update_for_owner(
    state: &AppState,
    scope: Scope,
    slug: String,
    def: PackService,
) -> Result<ServiceView, ApiError> {
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    validate_change(
        &state.stores(),
        scope,
        PendingChange::UpsertService(slug, def.clone()),
    )
    .await
    .map_err(ApiError::Validation)?;
    let service = service_from_pack(scope, parsed, &def).map_err(ApiError::BadRequest)?;
    state
        .stores()
        .service()
        .update(&service)
        .await
        .map_err(ApiError::from_store)?;
    Ok(to_view(&service))
}

async fn delete_for_owner(state: &AppState, scope: Scope, slug: String) -> Result<(), ApiError> {
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    validate_change(&state.stores(), scope, PendingChange::RemoveService(slug))
        .await
        .map_err(ApiError::Validation)?;
    state
        .stores()
        .service()
        .delete(scope, &parsed)
        .await
        .map_err(ApiError::from_store)?;
    Ok(())
}

pub(crate) async fn list_visible(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
) -> Result<Page<Tagged<ServiceView>>, ApiError> {
    let mut out = Vec::new();
    for scope in access::visible_scopes(state, caller, q.scope_kind()).await? {
        if scope.is_space() {
            out.extend(super::space::list_services(state).await?);
        } else {
            out.extend(list_for_owner(state, scope).await?);
        }
    }
    page_tagged(state, TagKind::Service, q, out, |v| v.slug.clone()).await
}

async fn get_view(state: &AppState, caller: &Caller, slug: &str) -> Result<ServiceView, ApiError> {
    let scope = access::readable(state, caller, Kind::Service, slug).await?;
    if scope.is_space() {
        return super::space::get_service(state, slug).await;
    }
    get_by_owner(state, scope, slug).await
}

pub(crate) async fn get_visible(
    state: &AppState,
    caller: &Caller,
    slug: &str,
) -> Result<Tagged<ServiceView>, ApiError> {
    let view = get_view(state, caller, slug).await?;
    tag_one(state, TagKind::Service, view, slug).await
}

pub(crate) async fn create_as(
    state: &AppState,
    caller: &Caller,
    scope: ScopeKind,
    slug: String,
    def: PackService,
) -> Result<ServiceView, ApiError> {
    let scope = access::create_scope(caller, Kind::Service, scope)?;
    if scope.is_space() {
        return super::space::put_service(state, caller, &slug, def, true).await;
    }
    create_for_owner(state, scope, slug, def).await
}

pub(crate) async fn update_as(
    state: &AppState,
    caller: &Caller,
    slug: String,
    def: PackService,
) -> Result<ServiceView, ApiError> {
    let scope = access::writable(state, caller, Kind::Service, &slug).await?;
    if scope.is_space() {
        return super::space::put_service(state, caller, &slug, def, false).await;
    }
    update_for_owner(state, scope, slug, def).await
}

pub(crate) async fn delete_as(
    state: &AppState,
    caller: &Caller,
    slug: String,
) -> Result<StatusCode, ApiError> {
    let scope = access::writable(state, caller, Kind::Service, &slug).await?;
    if scope.is_space() {
        return super::space::delete(state, caller, crate::model::ObjectKind::Service, &slug).await;
    }
    delete_for_owner(state, scope, slug).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<Tagged<ServiceView>>>, ApiError> {
    let q = ListQuery::from_raw(&<ServiceView as Listed>::SPEC, raw.as_deref())?;
    Ok(Json(list_visible(&state, &caller, &q).await?))
}

async fn get_one(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<Tagged<ServiceView>>, ApiError> {
    Ok(Json(get_visible(&state, &caller, &slug).await?))
}

async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<ServiceCreate>,
) -> Result<(StatusCode, Json<ServiceView>), ApiError> {
    let view = create_as(&state, &caller, body.scope, body.slug, body.def).await?;
    Ok((StatusCode::CREATED, Json(view)))
}

async fn update(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<PackService>,
) -> Result<Json<ServiceView>, ApiError> {
    Ok(Json(update_as(&state, &caller, slug, body).await?))
}

async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<StatusCode, ApiError> {
    delete_as(&state, &caller, slug).await
}
