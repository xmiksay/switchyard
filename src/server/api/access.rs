//! `authz` applied to the admin API and the MCP control plane: which scope a slug lives in, and
//! whether this caller may read, write or test-run it there.
//!
//! A slug the caller may not read answers exactly like a missing one (`404`). A space object a
//! member can read but not write answers `403` — its existence is no secret to them.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::authz::{self, Denied, Role};
use crate::model::{Scope, ScopeKind, Slug};
use crate::server::error::ApiError;
use crate::server::identity::Caller;
use crate::server::state::AppState;
use crate::store::RunVisibility;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Service,
    ExternalApp,
    Authorization,
    Instance,
    ApiCall,
    Script,
    Endpoint,
}

impl Kind {
    fn noun(self) -> &'static str {
        match self {
            Kind::Service => "service",
            Kind::ExternalApp => "external app",
            Kind::Authorization => "authorization",
            Kind::Instance => "instance",
            Kind::ApiCall => "api_call",
            Kind::Script => "script",
            Kind::Endpoint => "endpoint",
        }
    }
}

/// `?scope=space|personal` on a list route; absent means everything the caller can see.
#[derive(Debug, Default, Deserialize)]
pub struct ScopeQuery {
    #[serde(default)]
    pub scope: Option<ScopeKind>,
}

/// The scope half of every definition view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ScopeView {
    pub scope: ScopeKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_id: Option<Uuid>,
}

impl From<Scope> for ScopeView {
    fn from(scope: Scope) -> Self {
        Self {
            scope: scope.kind(),
            owner_id: scope.owner_id(),
        }
    }
}

fn not_found(kind: Kind, slug: &str) -> ApiError {
    ApiError::NotFound(format!("{} {slug:?} not found", kind.noun()))
}

fn denied(denied: Denied, kind: Kind, slug: &str) -> ApiError {
    match denied {
        Denied::NotFound => not_found(kind, slug),
        Denied::Forbidden => ApiError::Forbidden(format!(
            "only an admin may change space {}s until approvals land",
            kind.noun()
        )),
    }
}

async fn scope_of(state: &AppState, kind: Kind, slug: &str) -> Result<Option<Scope>, ApiError> {
    let Ok(parsed) = slug.parse::<Slug>() else {
        return Ok(None);
    };
    let stores = state.stores();
    let found = match kind {
        Kind::Service => stores.service().scope_of(&parsed).await,
        Kind::ExternalApp => stores.external_app().scope_of(&parsed).await,
        Kind::Authorization => stores.authorization().scope_of(&parsed).await,
        Kind::Instance => stores.instance().scope_of(&parsed).await,
        Kind::ApiCall => stores.api_call().scope_of(&parsed).await,
        Kind::Script => stores.script().scope_of(&parsed).await,
        Kind::Endpoint => stores.endpoint().scope_of(&parsed).await,
    };
    found.map_err(ApiError::from_store)
}

/// The scope of `slug`, if `caller` may read it.
pub async fn readable(
    state: &AppState,
    caller: &Caller,
    kind: Kind,
    slug: &str,
) -> Result<Scope, ApiError> {
    match scope_of(state, kind, slug).await? {
        Some(scope) if authz::can_read(&caller.principal, &scope) => Ok(scope),
        _ => Err(not_found(kind, slug)),
    }
}

/// The scope of `slug`, if `caller` may change or delete it.
pub async fn writable(
    state: &AppState,
    caller: &Caller,
    kind: Kind,
    slug: &str,
) -> Result<Scope, ApiError> {
    let scope = readable(state, caller, kind, slug).await?;
    authz::can_write(&caller.principal, &scope).map_err(|d| denied(d, kind, slug))?;
    Ok(scope)
}

/// The scope of `slug`, if `caller` may test-run it.
pub async fn testable(
    state: &AppState,
    caller: &Caller,
    kind: Kind,
    slug: &str,
) -> Result<Scope, ApiError> {
    let scope = readable(state, caller, kind, slug).await?;
    authz::can_test_run(&caller.principal, &scope).map_err(|d| match d {
        Denied::NotFound => not_found(kind, slug),
        Denied::Forbidden => ApiError::Forbidden(format!(
            "test-running a space {} takes approver or admin",
            kind.noun()
        )),
    })?;
    Ok(scope)
}

/// Where a new object goes: the caller's personal space (the default) or the space.
pub fn create_scope(caller: &Caller, kind: Kind, wanted: ScopeKind) -> Result<Scope, ApiError> {
    let scope = match wanted {
        ScopeKind::Personal => caller.personal_scope(),
        ScopeKind::Space => Scope::Space,
    };
    authz::can_write(&caller.principal, &scope).map_err(|d| match d {
        Denied::NotFound => ApiError::BadRequest("the CLI has no personal space".into()),
        Denied::Forbidden => denied(d, kind, ""),
    })?;
    Ok(scope)
}

/// Every scope a list should cover: the space (every member), the caller's personal space, and
/// — for `admin` — every other user's personal space too (read-only).
pub async fn visible_scopes(
    state: &AppState,
    caller: &Caller,
    filter: Option<ScopeKind>,
) -> Result<Vec<Scope>, ApiError> {
    let mut scopes = Vec::new();
    if filter != Some(ScopeKind::Personal) && authz::can_read(&caller.principal, &Scope::Space) {
        scopes.push(Scope::Space);
    }
    if filter != Some(ScopeKind::Space) {
        if caller.principal.is_admin() {
            let users = state
                .stores()
                .user()
                .list()
                .await
                .map_err(ApiError::from_store)?;
            scopes.extend(users.into_iter().map(|u| Scope::User(u.id)));
        } else if let Some(mine) = caller.principal.personal_scope() {
            scopes.push(mine);
        }
    }
    Ok(scopes)
}

/// `authz::can_read_run` as a store filter.
pub fn run_visibility(caller: &Caller) -> RunVisibility {
    let p = &caller.principal;
    match p.user_id {
        Some(user_id) if !p.perms.has(Role::Admin) => RunVisibility::For {
            user_id,
            review_slugs: p
                .perms
                .reviewable_endpoints()
                .iter()
                .map(|s| s.as_str().to_owned())
                .collect(),
        },
        _ => RunVisibility::All,
    }
}
