//! The cache of the Errors section's per-scope definition problems (#67), split from
//! `errors_state`: single-flight per (scope, generation).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::model::Scope;
use crate::server::state::AppState;

use super::ApiError;
use super::errors_view::StateItem;

/// One scope's build at one generation, shared by every request that asks for it.
type Cell = Arc<tokio::sync::OnceCell<Arc<Vec<StateItem>>>>;
type Entries = BTreeMap<Scope, (u64, Cell)>;

/// One scope's definition problems, valid for one generation. Single-flight per
/// (scope, generation): the first request puts an empty cell in the map and builds into it
/// outside the map's lock; concurrent requests for the same pair await that one build instead
/// of planning everything again. A failed build leaves the cell empty, so the next caller
/// retries. A request that read an older generation than the cached one takes the newer cell —
/// an older build never replaces a newer one ([`keep`]).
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

    pub(super) async fn definitions(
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
        self.shared(scope, generation, || {
            super::errors_state::definitions(state, scope)
        })
        .await
    }

    /// The cell for (`scope`, `generation`) — or a newer one already cached — filled by `build`
    /// unless another request already did or is doing it.
    async fn shared<F, Fut>(
        &self,
        scope: Scope,
        generation: u64,
        build: F,
    ) -> Result<Arc<Vec<StateItem>>, ApiError>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<Vec<StateItem>, ApiError>>,
    {
        let cell = {
            let mut entries = self.lock();
            match entries.get(&scope) {
                Some((g, cell)) if *g >= generation => Arc::clone(cell),
                _ => {
                    let cell = Cell::default();
                    keep(&mut entries, scope, generation, Arc::clone(&cell));
                    cell
                }
            }
        };
        let items = cell
            .get_or_try_init(|| async { build().await.map(Arc::new) })
            .await?;
        Ok(Arc::clone(items))
    }
}

/// Caches `cell`, for a build at `generation`, for `scope` — unless a newer generation's entry
/// is already there. An older generation's entry is never read again: drop it, so the cache
/// holds at most the newest generation's scopes.
fn keep(entries: &mut Entries, scope: Scope, generation: u64, cell: Cell) {
    entries.retain(|_, (g, _)| *g >= generation);
    if entries.get(&scope).is_some_and(|(g, _)| *g > generation) {
        return;
    }
    entries.insert(scope, (generation, cell));
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::server::api::errors_view::{StateCode, StateKind};

    fn items(n: usize) -> Vec<StateItem> {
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
        (0..n).map(item).collect()
    }

    fn cell(n: usize) -> Cell {
        Arc::new(tokio::sync::OnceCell::new_with(Some(Arc::new(items(n)))))
    }

    fn generations(entries: &Entries) -> Vec<(Scope, u64, usize)> {
        entries
            .iter()
            .map(|(s, (g, c))| (*s, *g, c.get().map_or(0, |i| i.len())))
            .collect()
    }

    #[test]
    fn an_older_build_never_replaces_a_newer_one() {
        let user = Scope::User(uuid::Uuid::from_u128(1));
        let mut entries = Entries::new();
        keep(&mut entries, Scope::Space, 5, cell(1));
        // A request that read generation 4 before the bump comes last: dropped.
        keep(&mut entries, Scope::Space, 4, cell(2));
        assert_eq!(generations(&entries), [(Scope::Space, 5, 1)]);
        // An older build of another scope is still cached; a newer one evicts it.
        keep(&mut entries, user, 4, cell(3));
        assert_eq!(generations(&entries), [(Scope::Space, 5, 1), (user, 4, 3)]);
        keep(&mut entries, Scope::Space, 6, cell(4));
        assert_eq!(generations(&entries), [(Scope::Space, 6, 4)]);
    }

    #[tokio::test]
    async fn concurrent_requests_share_one_build_per_scope_and_generation() {
        let cache = ErrorStateCache::default();
        let builds = AtomicUsize::new(0);
        let build = |n: usize| {
            let builds = &builds;
            move || async move {
                builds.fetch_add(1, Ordering::SeqCst);
                tokio::task::yield_now().await;
                Ok(items(n))
            }
        };
        let (a, b, c) = tokio::join!(
            cache.shared(Scope::Space, 7, build(1)),
            cache.shared(Scope::Space, 7, build(2)),
            cache.shared(Scope::Space, 7, build(3)),
        );
        assert_eq!(
            builds.load(Ordering::SeqCst),
            1,
            "one build for three requests"
        );
        let lens = [a, b, c].map(|r| r.map(|i| i.len()).ok());
        assert_eq!(lens, [Some(1); 3], "all three see the one result");
        // A request that read an older generation takes the newer build, never builds.
        let old = cache.shared(Scope::Space, 6, build(9)).await;
        assert_eq!(old.map(|i| i.len()).ok(), Some(1));
        assert_eq!(builds.load(Ordering::SeqCst), 1);
        // A newer generation builds once more.
        let new = cache.shared(Scope::Space, 8, build(4)).await;
        assert_eq!(new.map(|i| i.len()).ok(), Some(4));
        assert_eq!(builds.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_failed_build_is_retried_by_the_next_request() {
        let cache = ErrorStateCache::default();
        let failed = cache
            .shared(Scope::Space, 1, || async { Err(ApiError::Internal) })
            .await;
        assert!(failed.is_err());
        let ok = cache
            .shared(Scope::Space, 1, || async { Ok(items(2)) })
            .await;
        assert_eq!(ok.map(|i| i.len()).ok(), Some(2));
    }
}
