//! The broken-state half of the Errors section (#67), computed live and never stored, so an
//! item is gone the moment its object is fixed: definitions that fail to plan and broken
//! instances (per scope, cached per `meta.definitions_generation` — the badge asks on every
//! page), triggers with stored `problems` and runners that are not connected (read each time:
//! a few rows and the hub). Whose scopes is `authz::lists_errors`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::authz;
use crate::model::{EndpointItem, Runner, Scope, ScopeKind};
use crate::resolve::ResolveError;
use crate::server::state::AppState;

use super::errors_view::{StateCode, StateItem, StateKind};
use super::{ApiError, Caller};

type Entries = BTreeMap<Scope, (u64, Arc<Vec<StateItem>>)>;

/// One scope's definition problems, valid for one generation. Like `resolve::PlanCache`, a
/// build runs outside the lock; two requests racing past a bump both build, and either result
/// is right.
#[derive(Default)]
pub struct ErrorStateCache {
    entries: Mutex<Entries>,
}

impl ErrorStateCache {
    fn lock(&self) -> std::sync::MutexGuard<'_, Entries> {
        self.entries
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    async fn definitions(
        &self,
        state: &AppState,
        scope: Scope,
    ) -> Result<Arc<Vec<StateItem>>, ApiError> {
        // Read before building: a write meanwhile bumps past it, so the next request rebuilds.
        let generation = state
            .stores()
            .meta()
            .definitions_generation()
            .await
            .map_err(ApiError::from_store)?;
        if let Some((g, items)) = self.lock().get(&scope)
            && *g == generation
        {
            return Ok(Arc::clone(items));
        }
        let items = Arc::new(definitions(state, scope).await?);
        self.lock().insert(scope, (generation, Arc::clone(&items)));
        Ok(items)
    }
}

/// A plan failure as an item; the store failing is the request's error, not the object's.
fn plan_failed(
    kind: StateKind,
    scope: Scope,
    slug: &str,
    err: ResolveError,
) -> Result<StateItem, ApiError> {
    match err {
        ResolveError::Store(e) => {
            tracing::error!(error = %e, "errors: planning failed on the store");
            Err(ApiError::Internal)
        }
        err => Ok(StateItem::new(
            kind,
            scope,
            slug.to_owned(),
            slug.to_owned(),
            StateCode::PlanFailed,
            err.to_string(),
        )),
    }
}

/// Every endpoint, command and agent of `scope` that fails to plan — the plans
/// `versioning::problems` checks for the space — and every broken instance.
async fn definitions(state: &AppState, scope: Scope) -> Result<Vec<StateItem>, ApiError> {
    let stores = state.stores();
    let mut out = Vec::new();
    let endpoints = stores
        .endpoint()
        .list_all(scope)
        .await
        .map_err(ApiError::from_store)?;
    for e in endpoints {
        if let Err(err) = state.plans.get_or_build(&stores, scope, &e.slug).await {
            out.push(plan_failed(
                StateKind::Endpoint,
                scope,
                e.slug.as_str(),
                err,
            )?);
        }
    }
    let commands = stores
        .command()
        .list_all(scope)
        .await
        .map_err(ApiError::from_store)?;
    for c in commands {
        let item = EndpointItem::Command(c.slug.clone());
        if let Err(err) = crate::resolve::build_package_plan(&stores, scope, &item).await {
            out.push(plan_failed(
                StateKind::Command,
                scope,
                c.slug.as_str(),
                err,
            )?);
        }
    }
    let agents = stores
        .agent()
        .list_all(scope)
        .await
        .map_err(ApiError::from_store)?;
    for a in agents {
        if let Err(err) = crate::resolve::agent::agent_package(&stores, scope, &a.slug).await {
            out.push(plan_failed(StateKind::Agent, scope, a.slug.as_str(), err)?);
        }
    }
    let instances = stores
        .instance()
        .list(scope)
        .await
        .map_err(ApiError::from_store)?;
    for i in instances {
        if i.is_broken() {
            out.push(StateItem::new(
                StateKind::Instance,
                scope,
                i.slug.as_str().to_owned(),
                i.slug.as_str().to_owned(),
                StateCode::ServiceDeleted,
                "its service was deleted; repair it with a service or delete it".to_owned(),
            ));
        }
    }
    Ok(out)
}

/// Space hooks and schedules whose stored `problems` refuse every delivery or firing.
async fn triggers(state: &AppState) -> Result<Vec<StateItem>, ApiError> {
    let stores = state.stores();
    let (hooks, schedules) = (stores.hook(), stores.schedule());
    let (hooks, schedules) =
        tokio::try_join!(hooks.all(), schedules.all()).map_err(ApiError::from_store)?;
    let item = |kind, slug: &crate::model::Slug, problems: &[String]| {
        StateItem::new(
            kind,
            Scope::Space,
            slug.as_str().to_owned(),
            slug.as_str().to_owned(),
            StateCode::TriggerProblems,
            problems.join("; "),
        )
    };
    let mut out: Vec<StateItem> = hooks
        .iter()
        .filter(|h| !h.problems.is_empty())
        .map(|h| item(StateKind::Hook, &h.slug, &h.problems))
        .collect();
    out.extend(
        schedules
            .iter()
            .filter(|s| !s.problems.is_empty())
            .map(|s| item(StateKind::Schedule, &s.slug, &s.problems)),
    );
    Ok(out)
}

/// The runner as a state item, unless it is connected, revoked, or the pool of a k8s that is
/// switched off (its row stays, nothing can connect it). Known gap: a runner refused for an old
/// protocol is only `offline` here — the server records no refused `hello`.
fn runner_item(state: &AppState, r: Runner) -> Option<StateItem> {
    if r.revoked_at.is_some() || (r.k8s && state.k8s.is_none()) || state.hub.status(r.id).0 {
        return None;
    }
    let (message, since) = match r.last_seen_at {
        Some(seen) => ("not connected", seen),
        None => ("has never connected", r.created_at),
    };
    Some(StateItem {
        since: Some(since),
        ..StateItem::new(
            StateKind::Runner,
            r.scope,
            r.id.to_string(),
            r.name,
            StateCode::Offline,
            message.to_owned(),
        )
    })
}

/// The scopes whose state `caller` is shown, narrowed by a `scope` filter.
fn scopes(caller: &Caller, only: Option<ScopeKind>) -> Vec<Scope> {
    let p = &caller.principal;
    [Some(Scope::Space), p.personal_scope()]
        .into_iter()
        .flatten()
        .filter(|s| only.is_none_or(|k| s.kind() == k))
        .filter(|s| authz::lists_errors(p, s))
        .collect()
}

/// Every broken item `caller` is shown in the scopes `only` keeps (`None`: all).
pub(super) async fn collect(
    state: &AppState,
    caller: &Caller,
    only: Option<ScopeKind>,
) -> Result<Vec<StateItem>, ApiError> {
    let mut out = Vec::new();
    for scope in scopes(caller, only) {
        out.extend(
            state
                .error_state
                .definitions(state, scope)
                .await?
                .iter()
                .cloned(),
        );
        let runners = state.stores().runner().list(scope).await;
        out.extend(
            runners
                .map_err(ApiError::from_store)?
                .into_iter()
                .filter_map(|r| runner_item(state, r)),
        );
        // Triggers are space-only (Fáze H).
        if scope == Scope::Space {
            out.extend(triggers(state).await?);
        }
    }
    Ok(out)
}
