//! The broken-state half of the Errors section (#67), computed live and never stored, so an
//! item is gone the moment its object is fixed: definitions that fail to plan and broken
//! instances (per scope, cached per `meta.definitions_generation` — the badge asks on every
//! page; only a live change moves it, an approval or a personal write, never a pending space
//! draft, so saving a draft re-plans nothing), enabled triggers with stored `problems` and runners that are not connected or whose
//! token expired (read each time: a few rows and the hub). Whose scopes is
//! `authz::lists_errors`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};

use crate::authz;
use crate::model::{EndpointItem, Runner, Scope, ScopeKind};
use crate::resolve::ResolveError;
use crate::server::state::AppState;
use crate::store::ErrorTarget;

use super::errors_view::{StateCode, StateItem, StateKind};
use super::{ApiError, Caller};

type Entries = BTreeMap<Scope, (u64, Arc<Vec<StateItem>>)>;

/// One scope's definition problems, valid for one generation. Like `resolve::PlanCache`, a
/// build runs outside the lock; two requests racing past a bump both build, and either result
/// is right — but a slow build of an older generation never replaces a newer one ([`keep`]).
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
        keep(&mut self.lock(), scope, generation, Arc::clone(&items));
        Ok(items)
    }
}

/// Caches `items`, built at `generation`, for `scope` — unless a newer generation's entry is
/// already there (a request that read the counter after a bump finished first). An older
/// generation's entry is never read again: drop it, so the cache holds at most the newest
/// generation's scopes.
fn keep(entries: &mut Entries, scope: Scope, generation: u64, items: Arc<Vec<StateItem>>) {
    entries.retain(|_, (g, _)| *g >= generation);
    if entries.get(&scope).is_some_and(|(g, _)| *g > generation) {
        return;
    }
    entries.insert(scope, (generation, items));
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
    let (endpoint, command, agent, instance) = (
        stores.endpoint(),
        stores.command(),
        stores.agent(),
        stores.instance(),
    );
    let (endpoints, commands, agents, instances) = tokio::try_join!(
        endpoint.list_all(scope),
        command.list_all(scope),
        agent.list_all(scope),
        instance.list(scope),
    )
    .map_err(ApiError::from_store)?;
    // One plan at a time: the list is rebuilt only after a live change, and a fan-out over
    // every definition of a scope would hold that many connections at once.
    let mut out = Vec::new();
    for e in &endpoints {
        if let Err(err) = state.plans.get_or_build(&stores, scope, &e.slug).await {
            out.push(plan_failed(
                StateKind::Endpoint,
                scope,
                e.slug.as_str(),
                err,
            )?);
        }
    }
    for c in &commands {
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
    for a in &agents {
        if let Err(err) = crate::resolve::agent::agent_package(&stores, scope, &a.slug).await {
            out.push(plan_failed(StateKind::Agent, scope, a.slug.as_str(), err)?);
        }
    }
    for i in instances.iter().filter(|i| i.is_broken()) {
        out.push(StateItem::new(
            StateKind::Instance,
            scope,
            i.slug.as_str().to_owned(),
            i.slug.as_str().to_owned(),
            StateCode::ServiceDeleted,
            "its service was deleted; repair it with a service or delete it".to_owned(),
        ));
    }
    Ok(out)
}

/// Enabled space hooks and schedules whose stored `problems` refuse every delivery or firing. A
/// disabled one never fires (a plugin installs its hooks disabled), so its problems are not
/// an error yet.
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
        .filter(|h| h.enabled && !h.problems.is_empty())
        .map(|h| item(StateKind::Hook, &h.slug, &h.problems))
        .collect();
    out.extend(
        schedules
            .iter()
            .filter(|s| s.enabled && !s.problems.is_empty())
            .map(|s| item(StateKind::Schedule, &s.slug, &s.problems)),
    );
    Ok(out)
}

/// The runner as a state item, unless it is connected, revoked, or the pool of a k8s that is
/// switched off (its row stays, nothing can connect it). One whose token expired cannot connect
/// until it gets a new one — `token_expired`, not `offline`. Known gap: a runner refused for an
/// old protocol is only `offline` here — the server records no refused `hello`.
fn runner_item(state: &AppState, r: Runner, now: DateTime<Utc>) -> Option<StateItem> {
    if r.revoked_at.is_some() || (r.k8s && state.k8s.is_none()) || state.hub.status(r.id).0 {
        return None;
    }
    let (code, message, since) = match (r.token_expires_at, r.last_seen_at) {
        (Some(expired), _) if !r.usable(now) => (
            StateCode::TokenExpired,
            "its token expired, so it cannot connect; see the expiry report (Expiring)",
            expired,
        ),
        (_, Some(seen)) => (StateCode::Offline, "not connected", seen),
        (_, None) => (StateCode::Offline, "has never connected", r.created_at),
    };
    Some(StateItem {
        since: Some(since),
        ..StateItem::new(
            StateKind::Runner,
            r.scope,
            r.id.to_string(),
            r.name,
            code,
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

/// What [`collect`] gathers: a scope's cached definitions stay shared until listed.
#[derive(Default)]
pub(super) struct Collected {
    definitions: Vec<Arc<Vec<StateItem>>>,
    rest: Vec<StateItem>,
}

impl Collected {
    /// The badge kind of every item, without cloning the cached ones.
    pub(super) fn targets(&self) -> impl Iterator<Item = ErrorTarget> + '_ {
        self.definitions
            .iter()
            .flat_map(|d| d.iter())
            .chain(&self.rest)
            .map(|i| i.kind.target())
    }

    pub(super) fn into_items(self) -> Vec<StateItem> {
        let mut out: Vec<StateItem> = self
            .definitions
            .iter()
            .flat_map(|d| d.iter().cloned())
            .collect();
        out.extend(self.rest);
        out
    }
}

/// Every broken item `caller` is shown in the scopes `only` keeps (`None`: all).
pub(super) async fn collect(
    state: &AppState,
    caller: &Caller,
    only: Option<ScopeKind>,
) -> Result<Collected, ApiError> {
    let mut out = Collected::default();
    let now = Utc::now();
    for scope in scopes(caller, only) {
        out.definitions
            .push(state.error_state.definitions(state, scope).await?);
        let runners = state.stores().runner().list(scope).await;
        out.rest.extend(
            runners
                .map_err(ApiError::from_store)?
                .into_iter()
                .filter_map(|r| runner_item(state, r, now)),
        );
        // Triggers are space-only (Fáze H).
        if scope == Scope::Space {
            out.rest.extend(triggers(state).await?);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(n: usize) -> Arc<Vec<StateItem>> {
        let item = |i: usize| {
            StateItem::new(
                StateKind::Endpoint,
                Scope::Space,
                format!("e{i}"),
                format!("e{i}"),
                StateCode::PlanFailed,
                String::new(),
            )
        };
        Arc::new((0..n).map(item).collect())
    }

    fn generations(entries: &Entries) -> Vec<(Scope, u64, usize)> {
        entries
            .iter()
            .map(|(s, (g, i))| (*s, *g, i.len()))
            .collect()
    }

    #[test]
    fn an_older_build_never_replaces_a_newer_one() {
        let user = Scope::User(uuid::Uuid::from_u128(1));
        let mut entries = Entries::new();
        keep(&mut entries, Scope::Space, 5, items(1));
        // A request that read generation 4 before the bump finishes last: dropped.
        keep(&mut entries, Scope::Space, 4, items(2));
        assert_eq!(generations(&entries), [(Scope::Space, 5, 1)]);
        // An older build of another scope is still cached; a newer one evicts it.
        keep(&mut entries, user, 4, items(3));
        assert_eq!(generations(&entries), [(Scope::Space, 5, 1), (user, 4, 3)]);
        keep(&mut entries, Scope::Space, 6, items(4));
        assert_eq!(generations(&entries), [(Scope::Space, 6, 4)]);
        // The same generation built twice: either result is right, the last one stays.
        keep(&mut entries, Scope::Space, 6, items(5));
        assert_eq!(generations(&entries), [(Scope::Space, 6, 5)]);
    }
}
