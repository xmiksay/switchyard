//! `GET/POST/PUT/DELETE /api/api_calls[/{slug}]` and `POST /api/api_calls/{slug}/test`.
//!
//! `api_calls.slug` is unique across every scope, so this resource is addressed by its bare slug
//! — [`find`] does the lookup within the slug's scope. Moving an api_call to a different service
//! via `PUT` is rejected: `ApiCallStore::update` looks the existing row up by
//! `(service_slug, slug)`.

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::Value;

use crate::model::TagKind;
use crate::model::{ApiCall, Scope, ScopeKind};
use crate::pack::PackApiCall;
use crate::server::state::AppState;

use super::access::{self, Kind};
use super::convert::parse_slug;
use super::convert::{api_call_from_pack, api_call_to_pack};
use super::dto::{ApiCallCreate, ApiCallView};
use super::list_page::{Listed, page_tagged};
use super::list_query::{ListQuery, Page};
use super::object_tags::{Tagged, tag_one};
use super::test_run::{ApiCallTestResult, run_api_call_test};
use super::validate_write::{PendingChange, validate_change};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api_calls", get(list).post(create))
        .route("/api_calls/{slug}", get(get_one).put(update).delete(remove))
        .route("/api_calls/{slug}/test", post(test))
}

fn to_view(c: &ApiCall) -> ApiCallView {
    ApiCallView {
        slug: c.slug.as_str().to_owned(),
        scope: c.scope.into(),
        def: api_call_to_pack(c),
    }
}

// See `services.rs`'s own comment: the `_for_owner`/`find` functions below are the real logic,
// reused as-is by `server::mcp::control::api_calls`; the axum handlers are thin shims.

pub(crate) async fn find(state: &AppState, scope: Scope, slug: &str) -> Result<ApiCall, ApiError> {
    let all = state
        .stores()
        .api_call()
        .list_all(scope)
        .await
        .map_err(ApiError::from_store)?;
    all.into_iter()
        .find(|c| c.slug.as_str() == slug)
        .ok_or_else(|| ApiError::NotFound(format!("api_call {slug:?} not found")))
}

async fn list_for_owner(state: &AppState, scope: Scope) -> Result<Vec<ApiCallView>, ApiError> {
    let all = state
        .stores()
        .api_call()
        .list_all(scope)
        .await
        .map_err(ApiError::from_store)?;
    Ok(all.iter().map(to_view).collect())
}

async fn get_by_owner(state: &AppState, scope: Scope, slug: &str) -> Result<ApiCallView, ApiError> {
    Ok(to_view(&find(state, scope, slug).await?))
}

async fn create_for_owner(
    state: &AppState,
    scope: Scope,
    slug: String,
    def: PackApiCall,
) -> Result<ApiCallView, ApiError> {
    let parsed_slug = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    let service_slug = parse_slug(&def.service).map_err(ApiError::BadRequest)?;
    validate_change(
        &state.stores(),
        scope,
        PendingChange::UpsertApiCall(slug, def.clone()),
    )
    .await
    .map_err(ApiError::Validation)?;
    let call =
        api_call_from_pack(scope, parsed_slug, service_slug, &def).map_err(ApiError::BadRequest)?;
    state
        .stores()
        .api_call()
        .create(&call)
        .await
        .map_err(ApiError::from_store)?;
    Ok(to_view(&call))
}

async fn update_for_owner(
    state: &AppState,
    scope: Scope,
    slug: String,
    def: PackApiCall,
) -> Result<ApiCallView, ApiError> {
    let existing = find(state, scope, &slug).await?;
    if existing.service_slug.as_str() != def.service {
        return Err(ApiError::BadRequest(
            "cannot move an api_call to a different service via update; delete and recreate it \
             instead"
                .to_owned(),
        ));
    }
    validate_change(
        &state.stores(),
        scope,
        PendingChange::UpsertApiCall(slug.clone(), def.clone()),
    )
    .await
    .map_err(ApiError::Validation)?;
    let parsed_slug = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    let call = api_call_from_pack(scope, parsed_slug, existing.service_slug, &def)
        .map_err(ApiError::BadRequest)?;
    state
        .stores()
        .api_call()
        .update(&call)
        .await
        .map_err(ApiError::from_store)?;
    Ok(to_view(&call))
}

async fn delete_for_owner(state: &AppState, scope: Scope, slug: String) -> Result<(), ApiError> {
    let existing = find(state, scope, &slug).await?;
    validate_change(&state.stores(), scope, PendingChange::RemoveApiCall(slug))
        .await
        .map_err(ApiError::Validation)?;
    state
        .stores()
        .api_call()
        .delete(scope, &existing.service_slug, &existing.slug)
        .await
        .map_err(ApiError::from_store)?;
    Ok(())
}

pub(crate) async fn list_visible(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
) -> Result<Page<Tagged<ApiCallView>>, ApiError> {
    let mut out = Vec::new();
    for scope in access::visible_scopes(state, caller, q.scope_kind()).await? {
        if scope.is_space() {
            out.extend(super::space::list_api_calls(state).await?);
        } else {
            out.extend(list_for_owner(state, scope).await?);
        }
    }
    page_tagged(state, TagKind::ApiCall, q, out, |v| v.slug.clone()).await
}

async fn get_view(state: &AppState, caller: &Caller, slug: &str) -> Result<ApiCallView, ApiError> {
    let scope = access::readable(state, caller, Kind::ApiCall, slug).await?;
    if scope.is_space() {
        return super::space::get_api_call(state, slug).await;
    }
    get_by_owner(state, scope, slug).await
}

pub(crate) async fn get_visible(
    state: &AppState,
    caller: &Caller,
    slug: &str,
) -> Result<Tagged<ApiCallView>, ApiError> {
    let view = get_view(state, caller, slug).await?;
    tag_one(state, TagKind::ApiCall, view, slug).await
}

pub(crate) async fn create_as(
    state: &AppState,
    caller: &Caller,
    scope: ScopeKind,
    slug: String,
    def: PackApiCall,
) -> Result<ApiCallView, ApiError> {
    let scope = access::create_scope(caller, Kind::ApiCall, scope)?;
    if scope.is_space() {
        return super::space::put_api_call(state, caller, &slug, def, true).await;
    }
    create_for_owner(state, scope, slug, def).await
}

pub(crate) async fn update_as(
    state: &AppState,
    caller: &Caller,
    slug: String,
    def: PackApiCall,
) -> Result<ApiCallView, ApiError> {
    let scope = access::writable(state, caller, Kind::ApiCall, &slug).await?;
    if scope.is_space() {
        return super::space::put_api_call(state, caller, &slug, def, false).await;
    }
    update_for_owner(state, scope, slug, def).await
}

pub(crate) async fn delete_as(
    state: &AppState,
    caller: &Caller,
    slug: String,
) -> Result<StatusCode, ApiError> {
    let scope = access::writable(state, caller, Kind::ApiCall, &slug).await?;
    if scope.is_space() {
        return super::space::delete_api_call(state, caller, &slug).await;
    }
    delete_for_owner(state, scope, slug).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<Tagged<ApiCallView>>>, ApiError> {
    let q = ListQuery::from_raw(&<ApiCallView as Listed>::SPEC, raw.as_deref())?;
    Ok(Json(list_visible(&state, &caller, &q).await?))
}

async fn get_one(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<Tagged<ApiCallView>>, ApiError> {
    Ok(Json(get_visible(&state, &caller, &slug).await?))
}

async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<ApiCallCreate>,
) -> Result<(StatusCode, Json<ApiCallView>), ApiError> {
    let view = create_as(&state, &caller, body.scope, body.slug, body.def).await?;
    Ok((StatusCode::CREATED, Json(view)))
}

async fn update(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<PackApiCall>,
) -> Result<Json<ApiCallView>, ApiError> {
    Ok(Json(update_as(&state, &caller, slug, body).await?))
}

async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<StatusCode, ApiError> {
    delete_as(&state, &caller, slug).await
}

#[derive(Debug, Deserialize)]
struct TestBody {
    /// Missing or `null`: `{}` (issue #10).
    #[serde(default)]
    args: Option<Value>,
    endpoint: String,
    /// Return raw upstream bodies too (issue #9); the UI asks for them.
    #[serde(default)]
    include_raw: bool,
}

async fn test(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<TestBody>,
) -> Result<Json<ApiCallTestResult>, ApiError> {
    let api_call_slug = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    let endpoint_slug = parse_slug(&body.endpoint).map_err(ApiError::BadRequest)?;
    let result = run_api_call_test(
        &state,
        &endpoint_slug,
        &api_call_slug,
        super::test_run::TestOptions {
            args: body.args,
            include_raw: body.include_raw,
        },
        &caller,
    )
    .await?;
    Ok(Json(result))
}
