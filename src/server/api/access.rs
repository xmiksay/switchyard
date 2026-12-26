//! `authz` applied to the admin API and the MCP control plane: which scope a slug lives in, and
//! whether this caller may read, write or test-run it there.
//!
//! A slug the caller may not read answers exactly like a missing one (`404`). A space object a
//! member can read but not write answers `403` — its existence is no secret to them.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::authz::{self, Denied, EndpointGrants, Role};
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
    Command,
    Skill,
    Agent,
}

impl Kind {
    /// The versioned kind (an api_call is a member of its service's version).
    pub fn object_kind(self) -> Option<crate::model::ObjectKind> {
        use crate::model::ObjectKind as O;
        Some(match self {
            Kind::Service => O::Service,
            Kind::ExternalApp => O::ExternalApp,
            Kind::Authorization => O::Authorization,
            Kind::Instance => O::Instance,
            Kind::ApiCall => return None,
            Kind::Script => O::Script,
            Kind::Endpoint => O::Endpoint,
            Kind::Command => O::Command,
            Kind::Skill => O::Skill,
            Kind::Agent => O::Agent,
        })
    }

    fn noun(self) -> &'static str {
        match self {
            Kind::Service => "service",
            Kind::ExternalApp => "external app",
            Kind::Authorization => "authorization",
            Kind::Instance => "instance",
            Kind::ApiCall => "api_call",
            Kind::Script => "script",
            Kind::Endpoint => "endpoint",
            Kind::Command => "command",
            Kind::Skill => "skill",
            Kind::Agent => "agent",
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScopeView {
    pub scope: ScopeKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_id: Option<Uuid>,
    /// A space object's draft: what the view shows is its pending version (roadmap 2c).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending: Option<super::drafts::DraftView>,
}

impl From<Scope> for ScopeView {
    fn from(scope: Scope) -> Self {
        Self {
            scope: scope.kind(),
            owner_id: scope.owner_id(),
            pending: None,
        }
    }
}

impl ScopeView {
    /// A space view, with its draft.
    pub fn space(o: &crate::versioning::ObjectVersions) -> Self {
        Self {
            pending: super::drafts::draft_view(o),
            ..Scope::Space.into()
        }
    }
}

fn not_found(kind: Kind, slug: &str) -> ApiError {
    ApiError::NotFound(format!("{} {slug:?} not found", kind.noun()))
}

fn denied(denied: Denied, kind: Kind, slug: &str) -> ApiError {
    match denied {
        Denied::NotFound => not_found(kind, slug),
        Denied::Forbidden => ApiError::Forbidden(match kind {
            Kind::ExternalApp if slug.is_empty() => {
                "external apps are space-only and an admin's".to_owned()
            }
            Kind::ExternalApp | Kind::Authorization => {
                format!("only an admin may change space {}s", kind.noun())
            }
            _ => format!("changing space {}s takes editor or admin", kind.noun()),
        }),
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
        Kind::Command => stores.command().scope_of(&parsed).await,
        Kind::Skill => stores.skill().scope_of(&parsed).await,
        Kind::Agent => stores.agent().scope_of(&parsed).await,
    };
    match found.map_err(ApiError::from_store)? {
        Some(scope) => Ok(Some(scope)),
        // A space object that so far exists only as a draft.
        None => {
            let drafted = match kind.object_kind() {
                Some(k) => super::drafts::drafted(state, k, &parsed).await?,
                None => super::drafts::service_of_api_call(state, slug)
                    .await?
                    .is_some(),
            };
            Ok(drafted.then_some(Scope::Space))
        }
    }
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

/// The scope of `slug`, if `caller` may change or delete it (external apps and authorizations:
/// [`authz::can_write_credentials`]).
pub async fn writable(
    state: &AppState,
    caller: &Caller,
    kind: Kind,
    slug: &str,
) -> Result<Scope, ApiError> {
    let scope = readable(state, caller, kind, slug).await?;
    write_check(caller, kind, &scope).map_err(|d| denied(d, kind, slug))?;
    Ok(scope)
}

fn write_check(caller: &Caller, kind: Kind, scope: &Scope) -> Result<(), Denied> {
    match kind {
        Kind::ExternalApp => authz::can_write_external_app(&caller.principal, scope),
        Kind::Authorization => authz::can_write_credentials(&caller.principal, scope),
        _ => authz::can_write(&caller.principal, scope),
    }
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
    write_check(caller, kind, &scope).map_err(|d| match d {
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

/// `authz::can_read_run` as a store filter, narrowed to the credential's endpoint grants: a
/// restricted token reads only runs through (or under a run through) its endpoints — `admin`
/// included, or the restriction would not restrict it at all.
pub fn run_visibility(caller: &Caller) -> RunVisibility {
    let p = &caller.principal;
    match (p.subject, &p.endpoint_grants) {
        (authz::Subject::SpaceToken(token_id), _) => RunVisibility::Token(token_id),
        // Never an API caller; no token holds its id, so it reads nothing.
        (authz::Subject::SpaceTrigger(id), _) => RunVisibility::Token(id),
        // A run token never reaches the API.
        (authz::Subject::RunToken(id), _) => RunVisibility::Token(id),
        (authz::Subject::Cli, _) => RunVisibility::All,
        (authz::Subject::User(_), EndpointGrants::All) if p.perms.has(Role::Admin) => {
            RunVisibility::All
        }
        (authz::Subject::User(user_id), grants) => {
            let endpoints = match grants {
                EndpointGrants::All => None,
                EndpointGrants::Only(set) => Some(
                    set.iter()
                        .map(|s| s.as_str().to_owned())
                        .collect::<Vec<_>>(),
                ),
            };
            let review_slugs = match &endpoints {
                // An admin reviews every endpoint, so every one it is still granted.
                Some(set) if p.perms.has(Role::Admin) => set.clone(),
                _ => p
                    .perms
                    .reviewable_endpoints()
                    .iter()
                    .map(|s| s.as_str().to_owned())
                    .collect(),
            };
            let trigger_reviews = if p.perms.has(Role::Admin) {
                Vec::new()
            } else {
                p.perms
                    .reviewable_triggers()
                    .into_iter()
                    .map(|(k, s)| (k.as_str().to_owned(), s.as_str().to_owned()))
                    .collect()
            };
            RunVisibility::For {
                user_id,
                review_slugs,
                endpoints,
                trigger_reviews,
                agent_reads: p
                    .perms
                    .readable_agents()
                    .iter()
                    .map(|s| s.as_str().to_owned())
                    .collect(),
                agent_writes: p
                    .perms
                    .writable_agents()
                    .iter()
                    .map(|s| s.as_str().to_owned())
                    .collect(),
            }
        }
    }
}
