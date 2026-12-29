//! `GET /api/vars`, `PUT/DELETE /api/vars/{name}?scope=` (roadmap Fáze 12, session only — like
//! `/api/authorizations`): a scope's secret variables, like CI/CD variables. The value is
//! write-only: no response ever carries it, only the name and who set it when. Not versioned —
//! a write counts at once (space: `admin`; personal: its owner). A command or agent names the
//! variables its process receives in `vars`; the MCP control plane only lists names
//! ([`list_visible`]). A row carries its `tags` (#53; set by `PUT /api/object_tags/var/
//! {space|personal}:NAME`).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, put};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::authz;
use crate::model::{Scope, ScopeKind, ScopeVar, TagKind, var_key};
use crate::secret::Secret;
use crate::server::state::AppState;

use super::access::ScopeQuery;
use super::object_tags::{Tagged, tag_one};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/vars", get(list))
        .route("/vars/{name}", put(set).delete(remove))
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct VarView {
    name: String,
    scope: ScopeKind,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    updated_by: Option<Uuid>,
}

fn view(v: ScopeVar) -> VarView {
    VarView {
        name: v.name,
        scope: v.scope.kind(),
        created_at: v.created_at,
        updated_at: v.updated_at,
        updated_by: v.updated_by,
    }
}

/// The variables the caller may see: the space's names and their own personal ones (`filter`
/// narrows to one), never a value, each with its tags (#53). What the MCP control plane's
/// `var.list` returns too.
pub(crate) async fn list_visible(
    state: &AppState,
    caller: &Caller,
    filter: Option<ScopeKind>,
) -> Result<Vec<Tagged<VarView>>, ApiError> {
    let mut scopes = Vec::new();
    if filter != Some(ScopeKind::Personal) {
        scopes.push(Scope::Space);
    }
    if filter != Some(ScopeKind::Space)
        && let Some(mine) = caller.principal.personal_scope()
    {
        scopes.push(mine);
    }
    let mut out = Vec::new();
    for scope in scopes {
        if authz::can_read_vars(&caller.principal, &scope).is_err() {
            continue;
        }
        let vars = state
            .stores()
            .var()
            .list(scope)
            .await
            .map_err(ApiError::from_store)?;
        out.extend(
            vars.into_iter()
                .map(|v| (var_key(&v.scope, &v.name), view(v))),
        );
    }
    let mut tags = state
        .stores()
        .tag()
        .of_kind(TagKind::Var)
        .await
        .map_err(ApiError::from_store)?;
    Ok(out
        .into_iter()
        .map(|(key, view)| Tagged {
            view,
            tags: tags.remove(&key).unwrap_or_default(),
        })
        .collect())
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    Query(q): Query<ScopeQuery>,
) -> Result<Json<Vec<Tagged<VarView>>>, ApiError> {
    Ok(Json(list_visible(&state, &caller, q.scope).await?))
}

/// The scope `?scope=` names, if the caller may write its variables; anything else is `404`
/// (a space variable a non-admin cannot write is `403`: the space's names are no secret).
fn writable(caller: &Caller, q: &ScopeQuery, name: &str) -> Result<Scope, ApiError> {
    let not_found = || ApiError::NotFound(format!("variable {name:?} not found"));
    let scope = match q.scope.unwrap_or_default() {
        ScopeKind::Space => Scope::Space,
        ScopeKind::Personal => caller.principal.personal_scope().ok_or_else(not_found)?,
    };
    if authz::can_write_vars(&caller.principal, &scope).is_err() {
        return Err(match scope {
            Scope::Space if authz::can_read_vars(&caller.principal, &scope).is_ok() => {
                ApiError::Forbidden("space variables are admin's".into())
            }
            _ => not_found(),
        });
    }
    Ok(scope)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VarSet {
    value: String,
}

async fn set(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<String>,
    Query(q): Query<ScopeQuery>,
    Json(body): Json<VarSet>,
) -> Result<Json<Tagged<VarView>>, ApiError> {
    let scope = writable(&caller, &q, &name)?;
    let errors: Vec<String> = [
        crate::model::var::check_name(&name),
        crate::model::var::check_value(&body.value),
    ]
    .into_iter()
    .filter_map(Result::err)
    .collect();
    if !errors.is_empty() {
        return Err(ApiError::Unprocessable(errors));
    }
    let value = Secret::from_raw(body.value);
    let var = state
        .stores()
        .var()
        .set(scope, &name, &value, caller.principal.user_id())
        .await
        .map_err(ApiError::from_store)?;
    let key = var_key(&var.scope, &var.name);
    Ok(Json(tag_one(&state, TagKind::Var, view(var), &key).await?))
}

async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<String>,
    Query(q): Query<ScopeQuery>,
) -> Result<StatusCode, ApiError> {
    let scope = writable(&caller, &q, &name)?;
    let deleted = state
        .stores()
        .var()
        .delete(scope, &name)
        .await
        .map_err(ApiError::from_store)?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::NotFound(format!("variable {name:?} not found")))
    }
}
