//! The in-memory token cache (identity §8): a minted token is reused until 60 s before it
//! expires, per (source, subject, app, scope) — never across users, since the subject and the
//! grant are part of the key. One mint per key at a time (single-flight): ten concurrent calls on
//! a cold key make one token request.
//!
//! Nothing here is persisted: a restart simply mints again. Expired entries are dropped on the
//! next insert, a key's single-flight lock once its last waiter is done; `purge_grant` runs on
//! logout, MCP grant revoke and `invalid_grant`; `purge_authorization` when an authorization
//! changes. A mint still in flight when a purge runs hands its token to the caller that asked
//! but does not cache it (`purges`), so nothing minted from a revoked grant outlives the purge.

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use uuid::Uuid;

use super::IssuedToken;
use crate::secret::Secret;

/// What a cached token was minted from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum SourceKey {
    /// A session or MCP grant.
    Grant(Uuid),
    /// sha256 of a raw IdP token presented on `/mcp`.
    Raw([u8; 32]),
    /// An `app` authorization (the app's own identity — no user).
    Authorization(Uuid),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TokenKey {
    pub source: SourceKey,
    pub subject: String,
    pub app: String,
    /// The requested scope, plus flow/audience where they matter.
    pub scope: String,
}

/// Seconds before expiry a cached token stops being handed out.
const SKEW: Duration = Duration::from_secs(60);
/// When the token endpoint does not say how long the token lives.
const DEFAULT_TTL: Duration = Duration::from_secs(300);
/// The longest a token is cached, whatever `expires_in` says (and `Instant + ttl` cannot overflow).
const MAX_TTL: Duration = Duration::from_secs(24 * 3600);

#[derive(Default)]
pub struct TokenCache {
    tokens: Mutex<BTreeMap<TokenKey, (Secret, Instant)>>,
    flights: Mutex<BTreeMap<TokenKey, Arc<tokio::sync::Mutex<()>>>>,
    /// Bumped by every purge: a mint that started before one does not store its token.
    purges: AtomicU64,
}

impl std::fmt::Debug for TokenCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TokenCache")
    }
}

impl TokenCache {
    pub fn new() -> Self {
        Self::default()
    }

    fn lookup(&self, key: &TokenKey) -> Option<Secret> {
        let tokens = self.tokens.lock().ok()?;
        let (token, valid_until) = tokens.get(key)?;
        (Instant::now() < *valid_until).then(|| token.clone())
    }

    /// The cached token for `key`, or the one `mint` produces (stored for next time).
    pub async fn get_or_mint<E, F, Fut>(&self, key: TokenKey, mint: F) -> Result<Secret, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<IssuedToken, E>>,
    {
        if let Some(token) = self.lookup(&key) {
            return Ok(token);
        }
        let flight = match self.flights.lock() {
            Ok(mut flights) => Arc::clone(flights.entry(key.clone()).or_default()),
            // A poisoned map only loses single-flight, never correctness.
            Err(_) => Arc::new(tokio::sync::Mutex::new(())),
        };
        let result = {
            let _guard = flight.lock().await;
            match self.lookup(&key) {
                Some(token) => Ok(token),
                None => self.mint_and_store(&key, mint).await,
            }
        };
        self.land(&key, flight);
        result
    }

    async fn mint_and_store<E, F, Fut>(&self, key: &TokenKey, mint: F) -> Result<Secret, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<IssuedToken, E>>,
    {
        let purges = self.purges.load(Ordering::SeqCst);
        let issued = mint().await?;
        let ttl = issued
            .expires_in
            .map(Duration::from_secs)
            .unwrap_or(DEFAULT_TTL)
            .min(MAX_TTL);
        let now = Instant::now();
        if let Ok(mut tokens) = self.tokens.lock()
            && self.purges.load(Ordering::SeqCst) == purges
        {
            // Expired entries go here, or a key never asked for again (a rotated raw IdP token)
            // would stay forever.
            tokens.retain(|_, (_, until)| *until > now);
            tokens.insert(
                key.clone(),
                (issued.access_token.clone(), now + ttl.saturating_sub(SKEW)),
            );
        }
        Ok(issued.access_token)
    }

    /// Drops `key`'s flight once nobody else waits on it. The count is read under the map lock,
    /// and a new waiter must take that lock to clone it, so none can slip in between.
    fn land(&self, key: &TokenKey, flight: Arc<tokio::sync::Mutex<()>>) {
        if let Ok(mut flights) = self.flights.lock()
            && flights
                .get(key)
                .is_some_and(|f| Arc::ptr_eq(f, &flight) && Arc::strong_count(f) == 2)
        {
            flights.remove(key);
        }
    }

    /// Drops the cached tokens `keep` refuses. Flights stay: they hold no token, and dropping
    /// one would let a second mint start beside the one in progress.
    fn retain(&self, keep: impl Fn(&TokenKey) -> bool) {
        if let Ok(mut tokens) = self.tokens.lock() {
            self.purges.fetch_add(1, Ordering::SeqCst);
            tokens.retain(|k, _| keep(k));
        }
    }

    /// Forgets everything minted from grant `grant_id` (logout, revoke, `invalid_grant`).
    pub fn purge_grant(&self, grant_id: Uuid) {
        self.retain(|k| k.source != SourceKey::Grant(grant_id));
    }

    /// Forgets every token minted for authorization `id` (it changed or was revoked).
    pub fn purge_authorization(&self, id: Uuid) {
        self.retain(|k| k.source != SourceKey::Authorization(id));
    }

    /// Forgets everything (an external app's secret changed, …).
    pub fn clear(&self) {
        self.retain(|_| false);
    }

    /// Number of cached tokens (tests and diagnostics).
    pub fn len(&self) -> usize {
        self.tokens.lock().map(|t| t.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[cfg(test)]
    fn flights_len(&self) -> usize {
        self.flights.lock().map(|f| f.len()).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn key(source: SourceKey, subject: &str) -> TokenKey {
        TokenKey {
            source,
            subject: subject.into(),
            app: "login".into(),
            scope: "api://crm/.default".into(),
        }
    }

    fn issued(v: &str, expires_in: u64) -> IssuedToken {
        IssuedToken {
            access_token: Secret::from_raw(v.into()),
            expires_in: Some(expires_in),
        }
    }

    #[tokio::test]
    async fn a_second_call_in_ttl_does_not_mint() {
        let cache = TokenCache::new();
        let mints = AtomicUsize::new(0);
        let k = key(SourceKey::Grant(Uuid::from_u128(1)), "a");
        for _ in 0..2 {
            let t = cache
                .get_or_mint::<(), _, _>(k.clone(), || async {
                    mints.fetch_add(1, Ordering::SeqCst);
                    Ok(issued("t", 3600))
                })
                .await
                .unwrap();
            assert_eq!(t.expose_for_token_request(), "t");
        }
        assert_eq!(mints.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_token_inside_the_skew_is_not_reused() {
        let cache = TokenCache::new();
        let mints = AtomicUsize::new(0);
        let k = key(SourceKey::Authorization(Uuid::from_u128(2)), "");
        for _ in 0..2 {
            cache
                .get_or_mint::<(), _, _>(k.clone(), || async {
                    mints.fetch_add(1, Ordering::SeqCst);
                    Ok(issued("t", 30))
                })
                .await
                .unwrap();
        }
        assert_eq!(mints.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn concurrent_cold_calls_mint_once() {
        let cache = Arc::new(TokenCache::new());
        let mints = Arc::new(AtomicUsize::new(0));
        let k = key(SourceKey::Grant(Uuid::from_u128(3)), "a");
        let mut tasks = Vec::new();
        for _ in 0..10 {
            let (cache, mints, k) = (cache.clone(), mints.clone(), k.clone());
            tasks.push(tokio::spawn(async move {
                cache
                    .get_or_mint::<(), _, _>(k, || async {
                        mints.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        Ok(issued("t", 3600))
                    })
                    .await
            }));
        }
        for t in tasks {
            t.await.unwrap().unwrap();
        }
        assert_eq!(mints.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn subjects_never_share_and_purge_forgets_a_grant() {
        let cache = TokenCache::new();
        let grant = Uuid::from_u128(4);
        let a = cache
            .get_or_mint::<(), _, _>(key(SourceKey::Grant(grant), "a"), || async {
                Ok(issued("ta", 3600))
            })
            .await
            .unwrap();
        let b = cache
            .get_or_mint::<(), _, _>(key(SourceKey::Grant(Uuid::from_u128(5)), "b"), || async {
                Ok(issued("tb", 3600))
            })
            .await
            .unwrap();
        assert_ne!(a.expose_for_token_request(), b.expose_for_token_request());
        assert_eq!(cache.len(), 2);
        cache.purge_grant(grant);
        assert_eq!(cache.len(), 1);
    }

    #[tokio::test]
    async fn an_expired_entry_is_gone_after_a_later_insert_and_flights_do_not_pile_up() {
        let cache = TokenCache::new();
        // 30 s lives inside the 60 s skew: expired the moment it is stored.
        cache
            .get_or_mint::<(), _, _>(key(SourceKey::Raw([1; 32]), "a"), || async {
                Ok(issued("old", 30))
            })
            .await
            .unwrap();
        assert_eq!(cache.len(), 1);
        cache
            .get_or_mint::<(), _, _>(key(SourceKey::Raw([2; 32]), "a"), || async {
                Ok(issued("new", 3600))
            })
            .await
            .unwrap();
        assert_eq!(cache.len(), 1, "the expired raw-token entry was dropped");
        assert_eq!(cache.flights_len(), 0);
    }

    #[tokio::test]
    async fn a_failed_mint_caches_nothing() {
        let cache = TokenCache::new();
        let k = key(SourceKey::Grant(Uuid::from_u128(6)), "a");
        let err = cache
            .get_or_mint(k, || async { Err::<IssuedToken, _>("nope") })
            .await
            .unwrap_err();
        assert_eq!(err, "nope");
        assert!(cache.is_empty());
        assert_eq!(cache.flights_len(), 0);
    }

    #[tokio::test]
    async fn an_absurd_expires_in_is_capped_instead_of_overflowing() {
        let cache = TokenCache::new();
        let k = key(SourceKey::Grant(Uuid::from_u128(7)), "a");
        cache
            .get_or_mint::<(), _, _>(k, || async { Ok(issued("t", u64::MAX)) })
            .await
            .unwrap();
        assert_eq!(cache.len(), 1);
    }

    #[tokio::test]
    async fn a_mint_in_flight_across_a_purge_is_not_cached() {
        let cache = TokenCache::new();
        let grant = Uuid::from_u128(8);
        let k = key(SourceKey::Grant(grant), "a");
        let t = cache
            .get_or_mint::<(), _, _>(k, || async {
                cache.purge_grant(grant);
                Ok(issued("t", 3600))
            })
            .await
            .unwrap();
        assert_eq!(
            t.expose_for_token_request(),
            "t",
            "the caller still gets it"
        );
        assert!(cache.is_empty(), "but it is not kept past the purge");
    }
}
