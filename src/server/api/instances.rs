//! `GET/POST/PUT/DELETE /api/instances[/{slug}]` — a service bound to an authorization (or none)
//! and its human-set origin (I5). Session only; the MCP control plane only reads them. The scope
//! rules (`authz::scope_rules`) are enforced by the store: a personal instance over a space
//! authorization is refused, one over another user's authorization answers "not found".
//!
//! A personal instance whose service was deleted reads back `"service": null, "broken": true`;
//! its owner deletes it or repairs it with a `PUT` naming a service.

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::model::TagKind;
use crate::model::{Instance, Origin, Scope, ScopeKind, Slug};
use crate::server::state::AppState;

use super::access::{self, Kind, ScopeView};
use super::convert::{parse_origin, parse_slug};
use super::list_page::{Listed, page_tagged};
use super::list_query::{ListQuery, Page};
use super::object_tags::{Tagged, tag_one};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/instances", get(list).post(create))
        .route("/instances/{slug}", get(get_one).put(update).delete(remove))
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceBody {
    /// Required on a write; `null` on read means broken (the service was deleted).
    #[serde(default)]
    pub service: Option<String>,
    /// `null` is the `none` authorization.
    #[serde(default)]
    pub authorization: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub audience: Option<String>,
    /// Defaults to the service's own origin.
    #[serde(default)]
    pub bound_origin: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct InstanceCreate {
    pub slug: String,
    #[serde(default)]
    pub scope: ScopeKind,
    #[serde(flatten)]
    pub def: InstanceBody,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstanceView {
    pub slug: String,
    #[serde(flatten)]
    pub scope: ScopeView,
    /// Its service was deleted: calls fail `service_deleted` until it is repaired or deleted.
    pub broken: bool,
    #[serde(flatten)]
    pub def: InstanceBody,
}

pub(crate) fn to_view(i: &Instance) -> InstanceView {
    InstanceView {
        slug: i.slug.as_str().to_owned(),
        scope: i.scope.into(),
        broken: i.is_broken(),
        def: InstanceBody {
            service: i.service_slug.as_ref().map(|s| s.as_str().to_owned()),
            authorization: i.authorization.as_ref().map(|a| a.as_str().to_owned()),
            scopes: i.scopes.clone(),
            audience: i.audience.clone(),
            bound_origin: Some(i.bound_origin.to_string()),
        },
    }
}

async fn from_body(
    state: &AppState,
    caller_scope: Option<Scope>,
    scope: Scope,
    slug: Slug,
    body: InstanceBody,
) -> Result<Instance, ApiError> {
    let service = body
        .service
        .as_deref()
        .ok_or_else(|| ApiError::BadRequest("an instance needs a service".to_owned()))?;
    let service_slug = parse_slug(service).map_err(ApiError::BadRequest)?;
    let bound_origin = match &body.bound_origin {
        Some(o) => parse_origin(o).map_err(ApiError::BadRequest)?,
        None => {
            // The service's own origin.
            let services = state.stores().service();
            let service_scope = services
                .scope_of(&service_slug)
                .await
                .map_err(ApiError::from_store)?
                // Only this user's or the space's: never read another user's service. The store
                // then decides whether the reference is allowed (the scope rules).
                .filter(|s| s.is_space() || *s == scope || Some(*s) == caller_scope)
                .ok_or_else(|| ApiError::NotFound(format!("service {service:?} not found")))?;
            let service = services
                .get_by_slug(service_scope, &service_slug)
                .await
                .map_err(ApiError::from_store)?
                .ok_or(ApiError::Internal)?;
            Origin::of(&service.base_url).map_err(|e| ApiError::BadRequest(e.to_string()))?
        }
    };
    Ok(Instance {
        scope,
        slug,
        service_slug: Some(service_slug),
        authorization: body
            .authorization
            .as_deref()
            .map(parse_slug)
            .transpose()
            .map_err(ApiError::BadRequest)?,
        scopes: body.scopes,
        audience: body.audience.filter(|a| !a.is_empty()),
        bound_origin,
    })
}

pub(crate) async fn list_visible(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
) -> Result<Page<Tagged<InstanceView>>, ApiError> {
    let mut out = Vec::new();
    for scope in access::visible_scopes(state, caller, q.scope_kind()).await? {
        if scope.is_space() {
            out.extend(super::space_bindings::list_instances(state).await?);
            continue;
        }
        let items = state
            .stores()
            .instance()
            .list(scope)
            .await
            .map_err(ApiError::from_store)?;
        out.extend(items.iter().map(to_view));
    }
    page_tagged(state, TagKind::Instance, q, out, |v| v.slug.clone()).await
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<Tagged<InstanceView>>>, ApiError> {
    let q = ListQuery::from_raw(&InstanceView::SPEC, raw.as_deref())?;
    Ok(Json(list_visible(&state, &caller, &q).await?))
}

async fn get_one(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<Tagged<InstanceView>>, ApiError> {
    let Json(view) = get_one_view(State(state.clone()), caller, Path(slug.clone())).await?;
    Ok(Json(tag_one(&state, TagKind::Instance, view, &slug).await?))
}

async fn get_one_view(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<InstanceView>, ApiError> {
    let scope = access::readable(&state, &caller, Kind::Instance, &slug).await?;
    if scope.is_space() {
        return Ok(Json(
            super::space_bindings::get_instance(&state, &slug).await?,
        ));
    }
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    let instance = state
        .stores()
        .instance()
        .get(scope, &parsed)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| ApiError::NotFound(format!("instance {slug:?} not found")))?;
    Ok(Json(to_view(&instance)))
}

async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<InstanceCreate>,
) -> Result<(StatusCode, Json<InstanceView>), ApiError> {
    let scope = access::create_scope(&caller, Kind::Instance, body.scope)?;
    if scope.is_space() {
        let view = super::space_bindings::put_instance(&state, &caller, &body.slug, body.def, true)
            .await?;
        return Ok((StatusCode::CREATED, Json(view)));
    }
    let slug = parse_slug(&body.slug).map_err(ApiError::BadRequest)?;
    let instance = from_body(
        &state,
        caller.principal.personal_scope(),
        scope,
        slug,
        body.def,
    )
    .await?;
    state
        .stores()
        .instance()
        .create(&instance)
        .await
        .map_err(ApiError::from_store)?;
    Ok((StatusCode::CREATED, Json(to_view(&instance))))
}

async fn update(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<InstanceBody>,
) -> Result<Json<InstanceView>, ApiError> {
    let scope = access::writable(&state, &caller, Kind::Instance, &slug).await?;
    if scope.is_space() {
        return Ok(Json(
            super::space_bindings::put_instance(&state, &caller, &slug, body, false).await?,
        ));
    }
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    let instance = from_body(
        &state,
        caller.principal.personal_scope(),
        scope,
        parsed,
        body,
    )
    .await?;
    state
        .stores()
        .instance()
        .update(&instance)
        .await
        .map_err(ApiError::from_store)?;
    Ok(Json(to_view(&instance)))
}

async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<StatusCode, ApiError> {
    let scope = access::writable(&state, &caller, Kind::Instance, &slug).await?;
    if scope.is_space() {
        return super::space_bindings::delete(
            &state,
            &caller,
            crate::model::ObjectKind::Instance,
            &slug,
        )
        .await;
    }
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    state
        .stores()
        .instance()
        .delete(scope, &parsed)
        .await
        .map_err(ApiError::from_store)?;
    Ok(StatusCode::NO_CONTENT)
}
