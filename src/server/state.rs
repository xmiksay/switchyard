//! `AppState`: the handful of heavyweight singletons every request handler needs. Deliberately
//! small — [`AppState::stores`] builds a fresh [`Stores`] façade on demand (chess-base's
//! on-demand-façade pattern), so adding a new store aggregate never means adding a new field
//! here.
//!
//! One field the skeleton plan sketched for this struct doesn't appear, because nothing in the
//! crate as built needs it held centrally:
//! - `limits` (a `runtime::fanout::ConcurrencyLimits`): built fresh per tool call from *that
//!   call's* `EndpointPlan` (`ConcurrencyLimits::build`, inside `runtime::run`) — there is
//!   no cross-request concurrency state to hold, only a per-run one already owned elsewhere.
//!
//! Noted here rather than silently dropped so a later chunk that actually needs request-scoped
//! concurrency limiting knows this is where the plan expected it and why it isn't.

use std::sync::Arc;

use sea_orm::DatabaseConnection;

use crate::config::Config;
use crate::credential::TokenCache;
use crate::credential::jwks::{AccessTokenPolicy, JwksValidator};
use crate::http::{SsrfPolicy, UpstreamPool};
use crate::resolve::PlanCache;
use crate::runtime::credentials::{LoginApp, Minter};
use crate::runtime::{Executor, RunRegistry};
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
    /// Minted downstream tokens and caller tokens (identity/T0), in memory only (identity §8).
    pub tokens: Arc<TokenCache>,
    /// Turns an instance's authorization into a header (`runtime::credentials`).
    pub minter: Arc<Minter>,
    /// Raw login-IdP access tokens on `/mcp` (2b) — `None` unless `SY_OIDC_ALLOWED_CLIENTS` is
    /// set.
    pub idp_tokens: Option<Arc<JwksValidator>>,
    /// The runs this process is running (roadmap 2d): cancel, wait and event streams.
    pub runs: Arc<RunRegistry>,
    /// Wakes the hook dispatcher and the scheduler (Fáze 3).
    pub triggers: Arc<super::triggers::TriggerSignals>,
    /// The runners connected to this server and the jobs waiting for them (Fáze 6).
    pub hub: Arc<crate::runner::Hub>,
    /// Where commands' processes run: a runner (Fáze 6, `exec::RunnerExecutor`); the server
    /// spawns no process itself (Rozhodnutí 6/O1).
    pub commands: Arc<dyn crate::exec::JobExecutor>,
    /// The k8s pool (Fáze 9): `None` without `SY_K8S_NAMESPACE` (or before [`Self::with_k8s`]).
    pub k8s: Option<Arc<crate::k8s::K8s>>,
    /// The Errors section's broken definitions per scope, generation-guarded (#67).
    pub error_state: Arc<super::api::errors_state::ErrorStateCache>,
    /// The leader lock this process holds (`serve`); `None` where nothing serves (tests).
    pub leader: Option<Arc<crate::db::Leader>>,
    /// Ends `serve` gracefully, as SIGTERM would — the leader lock was lost.
    pub shutdown: Arc<tokio::sync::Notify>,
}

impl AppState {
    pub fn new(
        db: DatabaseConnection,
        cfg: Arc<Config>,
        upstream: Arc<UpstreamPool>,
        plans: Arc<PlanCache>,
    ) -> Result<Self, crate::http::ClientBuildError> {
        let secrets: Arc<dyn SecretBackend> = Arc::new(cfg.keyring.clone());
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap_or_default();
        let tokens = Arc::new(TokenCache::new());
        let hub = Arc::new(crate::runner::Hub::new(cfg.runners.lease_ttl));
        let commands: Arc<dyn crate::exec::JobExecutor> =
            Arc::new(crate::exec::RunnerExecutor::new(
                Arc::clone(&hub),
                crate::store::RunStore::new(db.clone()),
                &cfg.runners,
            ));
        let login = cfg.oidc.as_ref().map(|o| LoginApp {
            issuer: o.issuer.to_string(),
            client_id: o.client_id.clone(),
            client_secret: o.client_secret.clone(),
        });
        // External apps' token endpoints (a user-set `issuer`) go through the SSRF-guarded
        // resolver (R2b/T9). No fallback to the plain client: that would fail open.
        let app_http = upstream.token_client()?;
        let subject_tokens = Arc::new(super::grant::GrantSubjectTokens::new(
            db.clone(),
            Arc::clone(&cfg),
            Arc::clone(&secrets),
            http.clone(),
            Arc::clone(&tokens),
        ));
        let minter = Arc::new(Minter::new(
            Arc::clone(&tokens),
            login,
            http.clone(),
            app_http,
            subject_tokens,
            cfg.federated_token_file.clone(),
        ));
        let idp_tokens = cfg
            .oidc
            .as_ref()
            .filter(|o| !o.allowed_clients.is_empty())
            .map(|o| {
                Arc::new(JwksValidator::new(
                    http.clone(),
                    AccessTokenPolicy {
                        issuer: o.issuer.to_string(),
                        audiences: o.audiences.iter().cloned().collect(),
                        allowed_clients: o.allowed_clients.iter().cloned().collect(),
                        tenant: o.tenant_id.clone(),
                        perms_claim: o.perms_claim.clone(),
                    },
                ))
            });
        Ok(Self {
            db,
            cfg,
            upstream,
            plans,
            secrets,
            http,
            tokens,
            minter,
            idp_tokens,
            runs: Arc::new(RunRegistry::new()),
            triggers: Arc::default(),
            hub,
            commands,
            k8s: None,
            error_state: Arc::default(),
            leader: None,
            shutdown: Arc::default(),
        })
    }

    /// The k8s pool over `api`, when `SY_K8S_NAMESPACE` configures one (Fáze 9).
    pub fn with_k8s(mut self, api: Arc<dyn crate::k8s::api::K8sApi>) -> Self {
        self.k8s = self
            .cfg
            .runners
            .k8s
            .clone()
            .map(|cfg| Arc::new(crate::k8s::K8s::new(cfg, api)));
        self
    }

    /// This state as the leader's: the supervisor watches the lock and `/healthz` reports it.
    pub fn with_leader(mut self, leader: Arc<crate::db::Leader>) -> Self {
        self.leader = Some(leader);
        self
    }

    /// The executor every run of this process goes through, configured from `cfg`.
    pub fn executor(&self) -> Arc<Executor> {
        Arc::new(
            Executor::new(self.stores(), self.upstream.clone(), self.ssrf_policy())
                .with_state_limits(self.cfg.state)
                .with_minter(self.minter.clone())
                .with_max_duration(self.cfg.run_max_duration)
                .with_agents(self.cfg.agents)
                .with_runs(self.runs.clone())
                .with_account_gate(self.account_gate())
                .with_commands(
                    self.commands.clone(),
                    self.cfg.commands.clone(),
                    self.cfg.runners.lease_ttl,
                )
                .with_k8s_start(
                    self.cfg
                        .runners
                        .k8s
                        .as_ref()
                        .map_or(std::time::Duration::ZERO, |k| k.start_timeout),
                ),
        )
    }

    /// `principal::load_principal` over this state, for a user who is not on a request.
    fn account_gate(&self) -> crate::runtime::AccountGate {
        let (stores, cfg) = (self.stores(), self.cfg.clone());
        Arc::new(move |user| {
            let (stores, cfg) = (stores.clone(), cfg.clone());
            Box::pin(async move {
                super::principal::load_principal(
                    &stores,
                    &cfg,
                    user,
                    crate::authz::EndpointGrants::All,
                )
                .await
            })
        })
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
