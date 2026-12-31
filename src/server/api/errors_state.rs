//! The broken-state half of the Errors section (#67), computed live and never stored, so an
//! item is gone the moment its object is fixed: definitions that break a pack rule or fail to
//! plan and broken instances (per scope, cached per generation — the badge asks on every page;
//! only a live change moves it, an approval or a personal write, never a pending space draft,
//! so saving a draft re-plans nothing; a personal write never the space's, #88), enabled
//! triggers with stored `problems` and runners that are not connected, were refused for their
//! protocol or whose token expired, and agent memory files merged from concurrent runs (#65)
//! (read each time: a few rows and the hub). Whose scopes is
//! `authz::lists_errors`.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};

use crate::authz;
use crate::model::{Runner, Scope, ScopeKind, TriggerKind};
use crate::runner::protocol::PROTOCOL;
use crate::server::state::AppState;
use crate::store::ErrorTarget;
use crate::versioning::problems::{Found, scan};

use super::errors_state_cache::Built;
pub use super::errors_state_cache::ErrorStateCache;
use super::errors_view::{StateCode, StateItem, StateKind};
use super::{ApiError, Caller};

/// The item of what `versioning::problems::scan` found, if the Errors section has a kind for its
/// object. A definition the store failed on is skipped — logged without its error's text, listed
/// as `check_failed` — so one bad read never fails the whole list.
fn found_item(scope: Scope, found: Found) -> Option<StateItem> {
    let (subject, code, message) = match found {
        Found::PackRule(subject, e) => (subject?, StateCode::PackRule, e.to_string()),
        Found::PlanFailed(subject, err) => (subject, StateCode::PlanFailed, err.to_string()),
        Found::Unchecked(subject, _) => {
            tracing::warn!(
                kind = subject.kind.as_str(),
                slug = %subject.slug,
                error_class = "store",
                "errors: a definition could not be checked; skipped"
            );
            let message = "could not be checked (the database failed); checked again on the \
                           next request"
                .to_owned();
            (subject, StateCode::CheckFailed, message)
        }
    };
    let kind = StateKind::of_definition(subject.kind)?;
    Some(StateItem::new(
        kind,
        scope,
        subject.slug.clone(),
        subject.slug,
        code,
        message,
    ))
}

/// Every definition of `scope` that breaks a pack rule or fails to plan — the space's are what
/// an approval checks (`versioning::problems`) — and every broken instance. One that does both
/// is listed for both: an endpoint above whose write ceiling a script was declared fails to plan
/// on the first such item, while its pack rule names every one, and a pack rule may be about
/// something else entirely.
pub(super) async fn definitions(state: &AppState, scope: Scope) -> Result<Built, ApiError> {
    let stores = state.stores();
    // One plan at a time: the list is rebuilt only after a live change, and a fan-out over
    // every definition of a scope would hold that many connections at once.
    let instance = stores.instance();
    let (found, instances) = tokio::try_join!(scan(&stores, scope, false), instance.list(scope))
        .map_err(ApiError::from_store)?;
    let complete = !found.iter().any(|f| matches!(f, Found::Unchecked(..)));
    let mut out: Vec<StateItem> = found
        .into_iter()
        .filter_map(|f| found_item(scope, f))
        .collect();
    out.extend(instances.iter().filter(|i| i.is_broken()).map(|i| {
        StateItem::new(
            StateKind::Instance,
            scope,
            i.slug.as_str().to_owned(),
            i.slug.as_str().to_owned(),
            StateCode::ServiceDeleted,
            "its service was deleted; repair it with a service or delete it".to_owned(),
        )
    }));
    Ok(Built {
        items: merge_pack_rules(out),
        complete,
    })
}

/// One `pack_rule` item per object, its rules' messages joined: a script can break several.
fn merge_pack_rules(items: Vec<StateItem>) -> Vec<StateItem> {
    let mut out: Vec<StateItem> = Vec::with_capacity(items.len());
    let mut at: BTreeMap<(StateKind, String), usize> = BTreeMap::new();
    for item in items {
        if item.code != StateCode::PackRule {
            out.push(item);
            continue;
        }
        match at.get(&(item.kind, item.key.clone())) {
            Some(&i) => {
                out[i].message.push_str("; ");
                out[i].message.push_str(&item.message);
            }
            None => {
                at.insert((item.kind, item.key.clone()), out.len());
                out.push(item);
            }
        }
    }
    out
}

/// Enabled space hooks and schedules whose stored `problems` refuse every delivery or firing,
/// in one query.
async fn triggers(state: &AppState) -> Result<Vec<StateItem>, ApiError> {
    let broken = state.stores().error_events().broken_triggers().await;
    Ok(broken
        .map_err(ApiError::from_store)?
        .into_iter()
        .map(|t| {
            let kind = match t.kind {
                TriggerKind::Hook => StateKind::Hook,
                TriggerKind::Schedule => StateKind::Schedule,
            };
            StateItem::new(
                kind,
                Scope::Space,
                t.slug.as_str().to_owned(),
                t.slug.as_str().to_owned(),
                StateCode::TriggerProblems,
                t.problems.join("; "),
            )
        })
        .collect())
}

/// The live memory files of `scope`'s agents flagged conflict (issue #65): one item per file,
/// keyed by the agent's slug (its tags), gone once a person saves the file (unchanged too) or a run
/// rewrites it without markers. Read each time — never cached.
async fn memory_conflicts(state: &AppState, scope: Scope) -> Result<Vec<StateItem>, ApiError> {
    let found = state.stores().memory().conflicts(scope).await;
    Ok(found
        .map_err(ApiError::from_store)?
        .into_iter()
        .map(|c| StateItem {
            since: Some(c.updated_at),
            ..StateItem::new(
                StateKind::AgentMemory,
                scope,
                c.agent.as_str().to_owned(),
                format!("{}/{}.md", c.agent.as_str(), c.file),
                StateCode::MemoryConflict,
                if c.markers {
                    "merge markers from concurrent runs; resolve by saving the file"
                } else {
                    "changed concurrently (kept over a delete, or only the last write kept); \
                     check the change log and save the file"
                }
                .to_owned(),
            )
        })
        .collect())
}

/// Why a runner's `hello` at `protocol` was refused, by which side is behind; `None` at the
/// server's own protocol, which this server would accept (an older server recorded it): the
/// runner is merely offline.
fn refusal_message(protocol: u32) -> Option<String> {
    use std::cmp::Ordering;
    let (than, upgrade) = match protocol.cmp(&PROTOCOL) {
        Ordering::Less => ("older", "runner"),
        Ordering::Greater => ("newer", "server"),
        Ordering::Equal => return None,
    };
    Some(format!(
        "refused: protocol v{protocol} is {than} than the server's v{PROTOCOL}; upgrade the \
         {upgrade}"
    ))
}

/// The runner as a state item, unless it is connected, revoked, or the pool of a k8s that is
/// switched off (its row stays, nothing can connect it). One whose token expired cannot connect
/// until it gets a new one — `token_expired`, not `offline`; one whose last `hello` was refused
/// for its protocol must be upgraded, or the server must — `protocol_refused` (#88).
fn runner_item(state: &AppState, r: Runner, now: DateTime<Utc>) -> Option<StateItem> {
    if r.revoked_at.is_some() || (r.k8s && state.k8s.is_none()) || state.hub.status(r.id).0 {
        return None;
    }
    let refused = r
        .refused
        .and_then(|f| refusal_message(f.protocol).map(|message| (message, f.at)));
    let (code, message, since) = match (r.token_expires_at, refused, r.last_seen_at) {
        (Some(expired), _, _) if !r.usable(now) => (
            StateCode::TokenExpired,
            "its token expired, so it cannot connect; see the expiry report (Expiring)".to_owned(),
            expired,
        ),
        (_, Some((message, at)), _) => (StateCode::ProtocolRefused, message, at),
        (_, None, Some(seen)) => (StateCode::Offline, "not connected".to_owned(), seen),
        (_, None, None) => (
            StateCode::Offline,
            "has never connected".to_owned(),
            r.created_at,
        ),
    };
    Some(StateItem {
        since: Some(since),
        ..StateItem::new(
            StateKind::Runner,
            r.scope,
            r.id.to_string(),
            r.name,
            code,
            message,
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
        out.rest.extend(memory_conflicts(state, scope).await?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The advice names the side that is behind; the server's own protocol is no refusal.
    #[test]
    fn a_refusal_says_which_side_to_upgrade() {
        assert_eq!(
            refusal_message(PROTOCOL - 1),
            Some(format!(
                "refused: protocol v{} is older than the server's v{PROTOCOL}; upgrade the runner",
                PROTOCOL - 1
            ))
        );
        assert_eq!(
            refusal_message(PROTOCOL + 1),
            Some(format!(
                "refused: protocol v{} is newer than the server's v{PROTOCOL}; upgrade the server",
                PROTOCOL + 1
            ))
        );
        assert_eq!(refusal_message(PROTOCOL), None);
    }
}
