//! What the hook and schedule routes share (roadmap Fáze 3): who may read or manage a trigger,
//! which script it may target, and the static check on save — `422` with every problem when an
//! enabled trigger does not check (a disabled one is saved with its problems).

use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::authz::{self, Denied, EndpointGrants, Principal};
use crate::model::{Scope, ScopeKind, Slug, TriggerKind, TriggerTarget};
use crate::server::state::AppState;
use crate::trigger::Acting;

use super::access::ScopeView;
use super::{ApiError, Caller};

/// The scope a new trigger goes to, if `caller` may manage triggers there.
pub(crate) fn create_scope(caller: &Caller, wanted: ScopeKind) -> Result<Scope, ApiError> {
    let scope = match wanted {
        ScopeKind::Space => Scope::Space,
        ScopeKind::Personal => caller
            .principal
            .personal_scope()
            .ok_or_else(|| ApiError::BadRequest("the CLI has no personal space".into()))?,
    };
    manage(caller, &scope, "")?;
    Ok(scope)
}

/// `admin` for a space trigger, the owner for a personal one.
pub(crate) fn manage(caller: &Caller, scope: &Scope, slug: &str) -> Result<(), ApiError> {
    authz::can_manage_trigger(&caller.principal, scope).map_err(|d| match d {
        Denied::Forbidden => ApiError::Forbidden("only an admin may change space triggers".into()),
        Denied::NotFound => not_found(slug),
    })
}

/// A trigger's definition reads like any object of its scope.
pub(crate) fn read(caller: &Caller, scope: &Scope, slug: &str) -> Result<(), ApiError> {
    if authz::can_read(&caller.principal, scope) {
        Ok(())
    } else {
        Err(not_found(slug))
    }
}

/// Its deliveries, firings and runs: `admin`, the trigger's reviewer, the owner.
pub(crate) fn review(
    caller: &Caller,
    kind: TriggerKind,
    slug: &Slug,
    scope: &Scope,
) -> Result<(), ApiError> {
    if authz::can_read_trigger(&caller.principal, kind, slug, scope) {
        Ok(())
    } else {
        Err(not_found(slug.as_str()))
    }
}

pub(crate) fn not_found(slug: &str) -> ApiError {
    ApiError::NotFound(format!("trigger {slug:?} not found"))
}

pub(crate) fn parse_slug(s: &str) -> Result<Slug, ApiError> {
    s.parse()
        .map_err(|e| ApiError::BadRequest(format!("invalid slug {s:?}: {e}")))
}

/// The script `script` as the target of a trigger in `scope`: a space trigger's must be a space
/// script, a personal one's its owner's or a space one — anything else is "not found".
pub(crate) async fn target(
    state: &AppState,
    scope: &Scope,
    script: Option<&str>,
) -> Result<Option<TriggerTarget>, ApiError> {
    let Some(script) = script.filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let slug = parse_slug(script)?;
    let found = state
        .stores()
        .script()
        .scope_of(&slug)
        .await
        .map_err(ApiError::from_store)?;
    match found {
        Some(s) if s == Scope::Space || s == *scope => Ok(Some(TriggerTarget {
            script: slug,
            scope: s,
        })),
        _ => Err(ApiError::BadRequest(format!("script {script:?} not found"))),
    }
}

/// How a trigger being saved by `caller` will act: a space one as itself, a personal one as its
/// owner (the caller) with their trigger grant, if any.
pub(crate) async fn acting(
    state: &AppState,
    caller: &Caller,
    scope: &Scope,
    id: Option<Uuid>,
) -> Result<Acting, ApiError> {
    match scope {
        Scope::Space => Ok(Acting {
            who: Principal::space_trigger(id.unwrap_or_default()),
            delegation: false,
        }),
        Scope::User(owner) => {
            let grant = state
                .stores()
                .grant()
                .trigger_of(*owner)
                .await
                .map_err(ApiError::from_store)?;
            let who = Principal::user(
                *owner,
                Arc::clone(&caller.principal.perms),
                EndpointGrants::All,
            );
            Ok(Acting {
                who,
                delegation: grant.is_some(),
            })
        }
    }
}

/// A trigger about to be saved.
pub(crate) struct Proposed<'a> {
    pub kind: TriggerKind,
    pub scope: &'a Scope,
    /// `None` for a new one.
    pub id: Option<Uuid>,
    pub target: Option<&'a TriggerTarget>,
    pub args: &'a Value,
    pub enabled: bool,
}

/// The static check of a trigger about to be saved; `422` when it is to be enabled and fails.
pub(crate) async fn check(
    state: &AppState,
    caller: &Caller,
    p: Proposed<'_>,
) -> Result<Vec<String>, ApiError> {
    let acting = acting(state, caller, p.scope, p.id).await?;
    let problems =
        crate::trigger::problems(&state.stores(), p.kind, p.scope, p.target, p.args, &acting).await;
    if p.enabled && !problems.is_empty() {
        return Err(ApiError::Unprocessable(problems));
    }
    Ok(problems)
}

/// What every trigger view shows besides its own fields.
#[derive(Debug, Serialize)]
pub(crate) struct TriggerHead {
    pub slug: String,
    #[serde(flatten)]
    pub scope: ScopeView,
    pub description: Option<String>,
    /// The script it starts (`None`: none set, or deleted).
    pub script: Option<String>,
    pub script_scope: Option<ScopeKind>,
    pub enabled: bool,
    /// Why it may not fire; empty when it may.
    pub problems: Vec<String>,
    /// It may not fire: problems, or no script.
    pub broken: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn head(
    slug: &Slug,
    scope: Scope,
    description: &Option<String>,
    target: &Option<TriggerTarget>,
    enabled: bool,
    problems: &[String],
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
) -> TriggerHead {
    TriggerHead {
        slug: slug.as_str().to_owned(),
        scope: scope.into(),
        description: description.clone(),
        script: target.as_ref().map(|t| t.script.as_str().to_owned()),
        script_scope: target.as_ref().map(|t| t.scope.kind()),
        enabled,
        problems: problems.to_vec(),
        broken: !problems.is_empty() || target.is_none(),
        created_at: created_at.to_rfc3339(),
        updated_at: updated_at.to_rfc3339(),
    }
}

/// Every scope a trigger list covers (the space, the caller's own, an admin's every user's).
pub(crate) async fn scopes(
    state: &AppState,
    caller: &Caller,
    filter: Option<ScopeKind>,
) -> Result<Vec<Scope>, ApiError> {
    super::access::visible_scopes(state, caller, filter).await
}
