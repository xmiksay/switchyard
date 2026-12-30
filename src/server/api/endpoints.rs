//! `GET/POST/PUT/DELETE /api/endpoints[/{slug}]` and `GET /api/endpoints/{slug}/plan` — the one
//! screen that shows a human something the YAML/DB rows can't: the resolved tool list with
//! generated schemas, plus the statically computed reachable-origin set (I2).

use serde::Serialize;
use serde_json::Value;

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};

use crate::model::TagKind;
use crate::model::{Budgets, EndpointDef, Scope, ScopeKind};
use crate::pack::PackEndpoint;
use crate::resolve::plan::ToolTarget;
use crate::server::state::AppState;

use super::access::{self, Kind};
use super::convert::parse_slug;
use super::convert::{endpoint_from_pack, endpoint_to_pack};
use super::dto::{EndpointCreate, EndpointView};
use super::list_page::{Listed, page_tagged};
use super::list_query::{ListQuery, Page};
use super::object_tags::{Tagged, tag_one};
use super::test_run::resolve_plan;
use super::validate_write::{PendingChange, validate_change};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/endpoints", get(list).post(create))
        .route("/endpoints/{slug}", get(get_one).put(update).delete(remove))
        .route("/endpoints/{slug}/plan", get(plan))
}

fn to_view(e: &EndpointDef) -> EndpointView {
    EndpointView {
        slug: e.slug.as_str().to_owned(),
        scope: e.scope.into(),
        def: endpoint_to_pack(e),
    }
}

// See `services.rs`'s own comment: the `_for_owner` functions below are the real logic, reused
// as-is by `server::mcp::control::endpoints`; the axum handlers are thin shims.

async fn list_for_owner(state: &AppState, scope: Scope) -> Result<Vec<EndpointView>, ApiError> {
    let all = state
        .stores()
        .endpoint()
        .list_all(scope)
        .await
        .map_err(ApiError::from_store)?;
    Ok(all.iter().map(to_view).collect())
}

async fn get_by_owner(
    state: &AppState,
    scope: Scope,
    slug: &str,
) -> Result<EndpointView, ApiError> {
    let parsed = parse_slug(slug).map_err(ApiError::BadRequest)?;
    let endpoint = state
        .stores()
        .endpoint()
        .get(scope, &parsed)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| ApiError::NotFound(format!("endpoint {slug:?} not found")))?;
    Ok(to_view(&endpoint))
}

async fn create_for_owner(
    state: &AppState,
    scope: Scope,
    slug: String,
    def: PackEndpoint,
) -> Result<EndpointView, ApiError> {
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    validate_change(
        &state.stores(),
        scope,
        PendingChange::UpsertEndpoint(slug, def.clone()),
    )
    .await
    .map_err(ApiError::Validation)?;
    let endpoint = endpoint_from_pack(scope, parsed, &def).map_err(ApiError::BadRequest)?;
    state
        .stores()
        .endpoint()
        .create(&endpoint)
        .await
        .map_err(ApiError::from_store)?;
    Ok(to_view(&endpoint))
}

async fn update_for_owner(
    state: &AppState,
    scope: Scope,
    slug: String,
    def: PackEndpoint,
) -> Result<EndpointView, ApiError> {
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    validate_change(
        &state.stores(),
        scope,
        PendingChange::UpsertEndpoint(slug, def.clone()),
    )
    .await
    .map_err(ApiError::Validation)?;
    let endpoint = endpoint_from_pack(scope, parsed, &def).map_err(ApiError::BadRequest)?;
    state
        .stores()
        .endpoint()
        .update(&endpoint)
        .await
        .map_err(ApiError::from_store)?;
    Ok(to_view(&endpoint))
}

async fn delete_for_owner(state: &AppState, scope: Scope, slug: String) -> Result<(), ApiError> {
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    validate_change(&state.stores(), scope, PendingChange::RemoveEndpoint(slug))
        .await
        .map_err(ApiError::Validation)?;
    state
        .stores()
        .endpoint()
        .delete(scope, &parsed)
        .await
        .map_err(ApiError::from_store)?;
    Ok(())
}

pub(crate) async fn list_visible(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
) -> Result<Page<Tagged<EndpointView>>, ApiError> {
    let mut out = Vec::new();
    for scope in access::visible_scopes(state, caller, q.scope_kind()).await? {
        if scope.is_space() {
            out.extend(super::space::list_endpoints(state).await?);
        } else {
            out.extend(list_for_owner(state, scope).await?);
        }
    }
    page_tagged(state, TagKind::Endpoint, q, out, |v| v.slug.clone()).await
}

async fn get_view(state: &AppState, caller: &Caller, slug: &str) -> Result<EndpointView, ApiError> {
    let scope = access::readable(state, caller, Kind::Endpoint, slug).await?;
    if scope.is_space() {
        return super::space::get_endpoint(state, slug).await;
    }
    get_by_owner(state, scope, slug).await
}

pub(crate) async fn get_visible(
    state: &AppState,
    caller: &Caller,
    slug: &str,
) -> Result<Tagged<EndpointView>, ApiError> {
    let view = get_view(state, caller, slug).await?;
    tag_one(state, TagKind::Endpoint, view, slug).await
}

pub(crate) async fn create_as(
    state: &AppState,
    caller: &Caller,
    scope: ScopeKind,
    slug: String,
    def: PackEndpoint,
) -> Result<EndpointView, ApiError> {
    let scope = access::create_scope(caller, Kind::Endpoint, scope)?;
    if scope.is_space() {
        return super::space::put_endpoint(state, caller, &slug, def, true).await;
    }
    create_for_owner(state, scope, slug, def).await
}

pub(crate) async fn update_as(
    state: &AppState,
    caller: &Caller,
    slug: String,
    def: PackEndpoint,
) -> Result<EndpointView, ApiError> {
    let scope = access::writable(state, caller, Kind::Endpoint, &slug).await?;
    if scope.is_space() {
        return super::space::put_endpoint(state, caller, &slug, def, false).await;
    }
    update_for_owner(state, scope, slug, def).await
}

pub(crate) async fn delete_as(
    state: &AppState,
    caller: &Caller,
    slug: String,
) -> Result<StatusCode, ApiError> {
    let scope = access::writable(state, caller, Kind::Endpoint, &slug).await?;
    if scope.is_space() {
        return super::space::delete(state, caller, crate::model::ObjectKind::Endpoint, &slug)
            .await;
    }
    delete_for_owner(state, scope, slug).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<Tagged<EndpointView>>>, ApiError> {
    let q = ListQuery::from_raw(&<EndpointView as Listed>::SPEC, raw.as_deref())?;
    Ok(Json(list_visible(&state, &caller, &q).await?))
}

async fn get_one(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<Tagged<EndpointView>>, ApiError> {
    Ok(Json(get_visible(&state, &caller, &slug).await?))
}

async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<EndpointCreate>,
) -> Result<(StatusCode, Json<EndpointView>), ApiError> {
    let view = create_as(&state, &caller, body.scope, body.slug, body.def).await?;
    Ok((StatusCode::CREATED, Json(view)))
}

async fn update(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<PackEndpoint>,
) -> Result<Json<EndpointView>, ApiError> {
    Ok(Json(update_as(&state, &caller, slug, body).await?))
}

async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<StatusCode, ApiError> {
    delete_as(&state, &caller, slug).await
}

#[derive(Debug, Serialize)]
struct BudgetsView {
    max_calls: Option<u32>,
    max_bytes: Option<u64>,
    wall_clock_ms: Option<u64>,
    max_pages: Option<u32>,
    max_concurrency: Option<u32>,
}

fn budgets_view(b: &Budgets) -> BudgetsView {
    BudgetsView {
        max_calls: b.max_calls,
        max_bytes: b.max_bytes,
        wall_clock_ms: b.wall_clock.map(|d| d.as_millis() as u64),
        max_pages: b.max_pages,
        max_concurrency: b.max_concurrency,
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct ToolView {
    name: String,
    input_schema: Value,
    /// `method` (an instance's api_call) or `script`.
    target_kind: &'static str,
    /// The api_call or script slug.
    target_slug: String,
    /// For a method: the instance it goes through.
    #[serde(skip_serializing_if = "Option::is_none")]
    instance: Option<String>,
    /// `read` | `write`: the target's declared access (issue #52; an agent is always `write`).
    access: &'static str,
    budgets: BudgetsView,
}

#[derive(Debug, Serialize)]
pub(crate) struct PlanView {
    slug: String,
    write_ceiling: &'static str,
    instructions: Option<String>,
    digest: String,
    budgets: BudgetsView,
    /// The statically computed reachable-origin set (I2) — the whole reason this route exists:
    /// it shows something no YAML/DB row can, by itself, tell a human.
    origins: Vec<String>,
    tools: Vec<ToolView>,
}

/// The real logic behind `plan`, reused by `server::mcp::control::endpoints`'s `endpoint.plan`
/// tool. Reading a plan only needs read access to the endpoint.
pub(crate) async fn plan_visible(
    state: &AppState,
    caller: &Caller,
    slug: &str,
) -> Result<PlanView, ApiError> {
    let scope: Scope = access::readable(state, caller, Kind::Endpoint, slug).await?;
    let endpoint_slug = parse_slug(slug).map_err(ApiError::BadRequest)?;
    let plan = resolve_plan(state, scope, &endpoint_slug).await?;

    let tools = plan
        .tools
        .iter()
        .map(|t| {
            let (target_kind, target_slug, instance) = match &t.target {
                ToolTarget::Method { instance, method } => (
                    "method",
                    method.as_str().to_owned(),
                    Some(instance.as_str().to_owned()),
                ),
                ToolTarget::Script(s) => ("script", s.as_str().to_owned(), None),
                ToolTarget::Nested { endpoint, tool } => {
                    ("endpoint", endpoint.as_str().to_owned(), Some(tool.clone()))
                }
                ToolTarget::Command(s) => ("command", s.as_str().to_owned(), None),
                ToolTarget::Agent(s) => ("agent", s.as_str().to_owned(), None),
            };
            ToolView {
                name: t.name.clone(),
                input_schema: t.input_schema.clone(),
                target_kind,
                target_slug,
                instance,
                access: plan.target_access(&t.target).as_str(),
                budgets: budgets_view(&t.budgets),
            }
        })
        .collect();

    Ok(PlanView {
        slug: plan.slug.as_str().to_owned(),
        write_ceiling: plan.write_ceiling.as_str(),
        instructions: plan.instructions.clone(),
        digest: plan.digest.clone(),
        budgets: budgets_view(&plan.budgets),
        origins: plan.origins.iter().map(|o| o.to_string()).collect(),
        tools,
    })
}

async fn plan(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<PlanView>, ApiError> {
    Ok(Json(plan_visible(&state, &caller, &slug).await?))
}
