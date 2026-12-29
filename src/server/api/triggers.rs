//! What the hook and schedule routes share (roadmap Fáze 3): who may read or manage a trigger,
//! which script it may target, and the static check on save — `422` with every problem when an
//! enabled trigger does not check (a disabled one is saved with its problems). Triggers belong
//! to the space alone (Fáze H): `admin` manages them, every member reads their definitions.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::authz::{self, Denied};
use crate::model::{Scope, Slug, TriggerKind, TriggerTarget};
use crate::server::state::AppState;
use crate::store::{RunOutcome, RunState};

use super::{ApiError, Caller};

/// Only `admin` changes a trigger; a member is refused, anyone else is told it does not exist.
pub(crate) fn manage(caller: &Caller, slug: &str) -> Result<(), ApiError> {
    authz::can_manage_trigger(&caller.principal).map_err(|d| match d {
        Denied::Forbidden => ApiError::Forbidden("only an admin may change triggers".into()),
        Denied::NotFound => not_found(slug),
    })
}

/// A trigger's definition reads like any space object.
pub(crate) fn read(caller: &Caller, slug: &str) -> Result<(), ApiError> {
    if authz::can_read(&caller.principal, &Scope::Space) {
        Ok(())
    } else {
        Err(not_found(slug))
    }
}

/// Its deliveries, firings and runs: `admin` and the trigger's reviewer.
pub(crate) fn review(caller: &Caller, kind: TriggerKind, slug: &Slug) -> Result<(), ApiError> {
    if authz::can_read_trigger(&caller.principal, kind, slug) {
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

/// The script `script` as a trigger's target: a space script — anything else is "not found".
pub(crate) async fn target(
    state: &AppState,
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
        Some(Scope::Space) => Ok(Some(TriggerTarget { script: slug })),
        _ => Err(ApiError::BadRequest(format!("script {script:?} not found"))),
    }
}

/// A trigger about to be saved.
pub(crate) struct Proposed<'a> {
    pub kind: TriggerKind,
    pub target: Option<&'a TriggerTarget>,
    pub args: &'a Value,
    pub enabled: bool,
}

/// The static check of a trigger about to be saved; `422` when it is to be enabled and fails.
pub(crate) async fn check(state: &AppState, p: Proposed<'_>) -> Result<Vec<String>, ApiError> {
    let problems = crate::trigger::problems(&state.stores(), p.kind, p.target, p.args)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "checking a trigger failed");
            ApiError::from_store(e)
        })?;
    if p.enabled && !problems.is_empty() {
        return Err(ApiError::Unprocessable(problems));
    }
    Ok(problems)
}

/// The state and outcome of the runs a page of firings or deliveries started, in one query.
/// Shown only beside a row the caller already reviews; nothing else of the run is read.
pub(crate) async fn run_states(
    state: &AppState,
    run_ids: impl Iterator<Item = Uuid>,
) -> Result<BTreeMap<Uuid, (RunState, Option<RunOutcome>)>, ApiError> {
    let ids: Vec<Uuid> = run_ids.collect();
    state
        .stores()
        .run()
        .states(&ids)
        .await
        .map_err(ApiError::from_store)
}

/// What every trigger view shows besides its own fields.
#[derive(Debug, Serialize)]
pub(crate) struct TriggerHead {
    pub slug: String,
    pub description: Option<String>,
    /// The script it starts (`None`: none set, or deleted).
    pub script: Option<String>,
    pub enabled: bool,
    /// Why it may not fire; empty when it may.
    pub problems: Vec<String>,
    /// It may not fire: problems, or no script.
    pub broken: bool,
    pub created_at: String,
    pub updated_at: String,
}

pub(crate) fn head(
    slug: &Slug,
    description: &Option<String>,
    target: &Option<TriggerTarget>,
    enabled: bool,
    problems: &[String],
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
) -> TriggerHead {
    TriggerHead {
        slug: slug.as_str().to_owned(),
        description: description.clone(),
        script: target.as_ref().map(|t| t.script.as_str().to_owned()),
        enabled,
        problems: problems.to_vec(),
        broken: !problems.is_empty() || target.is_none(),
        created_at: created_at.to_rfc3339(),
        updated_at: updated_at.to_rfc3339(),
    }
}
