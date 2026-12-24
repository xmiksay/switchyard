//! `AppState`: the handful of heavyweight singletons every request handler needs. Deliberately
//! small — [`AppState::stores`] builds a fresh [`Stores`] façade on demand (chess-base's
//! on-demand-façade pattern), so adding a new store aggregate never means adding a new field
//! here.
//!
//! Two fields the skeleton plan sketched for this struct don't appear, both for the same reason:
//! nothing in the crate as built actually needs them held centrally.
//! - `limits` (a `runtime::fanout::ConcurrencyLimits`): built fresh per tool call from *that
//!   call's* `EndpointPlan` (`ConcurrencyLimits::build`, inside `Executor::run_tool`) — there is
//!   no cross-request concurrency state to hold, only a per-run one already owned elsewhere.
//! - `secrets` (a `CredentialResolver`): never implemented in `secret/`. Every credential read
//!   goes straight through `secret::Secret::load(env_key)` at its one call site
//!   (`http::auth::apply`), so there is nothing for a resolver type to cache.
//!
//! Both are noted here rather than silently dropped so a later chunk that actually needs
//! request-scoped concurrency limiting or credential caching knows this is where the plan
//! expected it and why it isn't.

use std::sync::Arc;

use sea_orm::DatabaseConnection;

use crate::config::Config;
use crate::http::{SsrfPolicy, UpstreamPool};
use crate::resolve::PlanCache;
use crate::secret::SecretBackend;
use crate::store::Stores;

#[derive(Clone)]
pub struct AppState {
    pub db: DatabaseConnection,
    pub cfg: Arc<Config>,
    /// One `reqwest::Client` per service, guarded DNS resolver, SSRF policy baked in at
    /// construction — see `http::UpstreamPool`.
    pub upstream: Arc<UpstreamPool>,
    /// Compiled `EndpointPlan`s, generation-guarded against `meta.definitions_generation`.
    pub plans: Arc<PlanCache>,
    /// The crypto seam (`cfg.keyring` today), shared by every [`Stores`] this state builds.
    pub secrets: Arc<dyn SecretBackend>,
    /// The one client for talking to the login IdP (discovery, token, refresh).
    pub http: reqwest::Client,
}

impl AppState {
    pub fn new(
        db: DatabaseConnection,
        cfg: Arc<Config>,
        upstream: Arc<UpstreamPool>,
        plans: Arc<PlanCache>,
    ) -> Self {
        let secrets: Arc<dyn SecretBackend> = Arc::new(cfg.keyring.clone());
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap_or_default();
        Self {
            db,
            cfg,
            upstream,
            plans,
            secrets,
            http,
        }
    }

    /// One façade per aggregate, built fresh from the shared connection — see `store::Stores`'s
    /// own module doc for why this is a method here, not a field per aggregate.
    pub fn stores(&self) -> Stores {
        Stores::new(self.db.clone(), self.secrets.clone())
    }

    /// The SSRF policy every `runtime::Executor` this process builds must share. Derived from
    /// `cfg` on every call rather than cached — it is one `bool` wide, so caching it would only
    /// add a field for no measurable benefit.
    pub fn ssrf_policy(&self) -> SsrfPolicy {
        ssrf_policy_for(&self.cfg)
    }
}

fn ssrf_policy_for(cfg: &Config) -> SsrfPolicy {
    SsrfPolicy {
        allow_loopback: cfg.allow_loopback_upstream,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(allow_loopback: bool) -> Config {
        Config {
            base_url: "http://h:8080".into(),
            allow_loopback_upstream: allow_loopback,
            ..Config::for_tests()
        }
    }

    #[test]
    fn ssrf_policy_reflects_the_config_flag() {
        assert!(ssrf_policy_for(&cfg(true)).allow_loopback);
        assert!(!ssrf_policy_for(&cfg(false)).allow_loopback);
    }
}
