//! `GET/POST/PUT/DELETE /api/scripts[/{slug}]` and `POST /api/scripts/{slug}/test`.

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::Value;

use crate::model::TagKind;
use crate::model::{Scope, ScopeKind, ScriptDef};
use crate::pack::PackScript;
use crate::server::state::AppState;

use super::access::{self, Kind};
use super::convert::parse_slug;
use super::convert::{script_from_pack, script_to_pack};
use super::dto::{ScriptCreate, ScriptView};
use super::list_page::{Listed, page_tagged};
use super::list_query::{ListQuery, Page};
use super::object_tags::{Tagged, tag_one};
use super::test_run::{ScriptTestResult, run_script_test};
use super::validate_write::{PendingChange, validate_change};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/scripts", get(list).post(create))
        .route("/scripts/{slug}", get(get_one).put(update).delete(remove))
        .route("/scripts/{slug}/test", post(test))
}

fn to_view(s: &ScriptDef) -> ScriptView {
    ScriptView {
        slug: s.slug.as_str().to_owned(),
        scope: s.scope.into(),
        def: script_to_pack(s),
    }
}

// See `services.rs`'s own comment: the `_for_owner` functions below are the real logic, reused
// as-is by `server::mcp::control::scripts`; the axum handlers are thin shims.

async fn list_for_owner(state: &AppState, scope: Scope) -> Result<Vec<ScriptView>, ApiError> {
    let all = state
        .stores()
        .script()
        .list_all(scope)
        .await
        .map_err(ApiError::from_store)?;
    Ok(all.iter().map(to_view).collect())
}

async fn get_by_owner(state: &AppState, scope: Scope, slug: &str) -> Result<ScriptView, ApiError> {
    let parsed = parse_slug(slug).map_err(ApiError::BadRequest)?;
    let t = state
        .stores()
        .script()
        .get(scope, &parsed)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| ApiError::NotFound(format!("script {slug:?} not found")))?;
    Ok(to_view(&t))
}

async fn create_for_owner(
    state: &AppState,
    scope: Scope,
    slug: String,
    def: PackScript,
) -> Result<ScriptView, ApiError> {
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    validate_change(
        &state.stores(),
        scope,
        PendingChange::UpsertScript(slug, def.clone()),
    )
    .await
    .map_err(ApiError::Validation)?;
    let script = script_from_pack(scope, parsed, &def).map_err(ApiError::BadRequest)?;
    state
        .stores()
        .script()
        .create(&script)
        .await
        .map_err(ApiError::from_store)?;
    Ok(to_view(&script))
}

async fn update_for_owner(
    state: &AppState,
    scope: Scope,
    slug: String,
    def: PackScript,
) -> Result<ScriptView, ApiError> {
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    validate_change(
        &state.stores(),
        scope,
        PendingChange::UpsertScript(slug, def.clone()),
    )
    .await
    .map_err(ApiError::Validation)?;
    let script = script_from_pack(scope, parsed, &def).map_err(ApiError::BadRequest)?;
    state
        .stores()
        .script()
        .update(&script)
        .await
        .map_err(ApiError::from_store)?;
    Ok(to_view(&script))
}

async fn delete_for_owner(state: &AppState, scope: Scope, slug: String) -> Result<(), ApiError> {
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    validate_change(&state.stores(), scope, PendingChange::RemoveScript(slug))
        .await
        .map_err(ApiError::Validation)?;
    state
        .stores()
        .script()
        .delete(scope, &parsed)
        .await
        .map_err(ApiError::from_store)?;
    Ok(())
}

pub(crate) async fn list_visible(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
) -> Result<Page<Tagged<ScriptView>>, ApiError> {
    let mut out = Vec::new();
    for scope in access::visible_scopes(state, caller, q.scope_kind()).await? {
        if scope.is_space() {
            out.extend(super::space::list_scripts(state).await?);
        } else {
            out.extend(list_for_owner(state, scope).await?);
        }
    }
    page_tagged(state, TagKind::Script, q, out, |v| v.slug.clone()).await
}

async fn get_view(state: &AppState, caller: &Caller, slug: &str) -> Result<ScriptView, ApiError> {
    let scope = access::readable(state, caller, Kind::Script, slug).await?;
    if scope.is_space() {
        return super::space::get_script(state, slug).await;
    }
    get_by_owner(state, scope, slug).await
}

pub(crate) async fn get_visible(
    state: &AppState,
    caller: &Caller,
    slug: &str,
) -> Result<Tagged<ScriptView>, ApiError> {
    let view = get_view(state, caller, slug).await?;
    tag_one(state, TagKind::Script, view, slug).await
}

pub(crate) async fn create_as(
    state: &AppState,
    caller: &Caller,
    scope: ScopeKind,
    slug: String,
    def: PackScript,
) -> Result<ScriptView, ApiError> {
    let scope = access::create_scope(caller, Kind::Script, scope)?;
    if scope.is_space() {
        return super::space::put_script(state, caller, &slug, def, true).await;
    }
    create_for_owner(state, scope, slug, def).await
}

pub(crate) async fn update_as(
    state: &AppState,
    caller: &Caller,
    slug: String,
    def: PackScript,
) -> Result<ScriptView, ApiError> {
    let scope = access::writable(state, caller, Kind::Script, &slug).await?;
    if scope.is_space() {
        return super::space::put_script(state, caller, &slug, def, false).await;
    }
    update_for_owner(state, scope, slug, def).await
}

pub(crate) async fn delete_as(
    state: &AppState,
    caller: &Caller,
    slug: String,
) -> Result<StatusCode, ApiError> {
    let scope = access::writable(state, caller, Kind::Script, &slug).await?;
    if scope.is_space() {
        return super::space::delete(state, caller, crate::model::ObjectKind::Script, &slug).await;
    }
    delete_for_owner(state, scope, slug).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<Tagged<ScriptView>>>, ApiError> {
    let q = ListQuery::from_raw(&<ScriptView as Listed>::SPEC, raw.as_deref())?;
    Ok(Json(list_visible(&state, &caller, &q).await?))
}

async fn get_one(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<Tagged<ScriptView>>, ApiError> {
    Ok(Json(get_visible(&state, &caller, &slug).await?))
}

async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<ScriptCreate>,
) -> Result<(StatusCode, Json<ScriptView>), ApiError> {
    let view = create_as(&state, &caller, body.scope, body.slug, body.def).await?;
    Ok((StatusCode::CREATED, Json(view)))
}

async fn update(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<PackScript>,
) -> Result<Json<ScriptView>, ApiError> {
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
) -> Result<Json<ScriptTestResult>, ApiError> {
    let script_slug = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    let endpoint_slug = parse_slug(&body.endpoint).map_err(ApiError::BadRequest)?;
    let result = run_script_test(
        &state,
        &endpoint_slug,
        &script_slug,
        super::test_run::TestOptions {
            args: body.args,
            include_raw: body.include_raw,
        },
        &caller,
    )
    .await?;
    Ok(Json(result))
}
