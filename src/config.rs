//! Process configuration, resolved once at startup.
//!
//! Parsing is split into [`Config::from_env`] and [`Config::from_lookup`] so the whole layer is
//! unit-testable against a `HashMap` without mutating the process environment — `env::set_var`
//! in a test races every other test in the binary.

use anyhow::{Context, Result, bail};
use std::time::Duration;

use crate::model::StateLimits;
use crate::secret::{Keyring, Secret};

/// External OIDC provider configuration for human login (`server::oidc`). This crate is the
/// relying party here — a *consumer* of someone else's identity provider — which is a different
/// role from `server::oauth` (this crate acting as an authorization server for MCP clients).
///
/// `client_secret` is a [`Secret`], never a plain `String` (I4). It is the one credential that
/// lives in the environment: the login IdP is operator configuration, and it is also the
/// built-in `login` external app every `delegated` authorization uses (roadmap 2b, O1). Every
/// other secret is sealed in the database (O3).
#[derive(Clone, Debug)]
pub struct OidcConfig {
    /// Issuer URL, no trailing slash. `{issuer}/.well-known/openid-configuration` is where
    /// `server::oidc::discover` finds the authorization/token/userinfo endpoints.
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Secret,
    /// `{base_url}/login/oidc/callback` — computed once here so every caller uses the same
    /// value rather than re-deriving it (and risking a mismatch the provider would reject).
    pub redirect_uri: String,
    /// `SY_OIDC_PERMS_CLAIM` (default `perms`): the ID token claim holding the permission array.
    pub perms_claim: String,
    /// `SY_OIDC_EXTRA_SCOPES`, space-separated, requested on top of `openid profile email
    /// offline_access` — typically switchyard's own API scope (`api://switchyard/access`).
    pub extra_scopes: Vec<String>,
    /// `SY_OIDC_ALLOWED_CLIENTS`: `azp`/`appid` values whose raw access tokens `/mcp` accepts.
    /// Empty turns raw IdP tokens off.
    pub allowed_clients: Vec<String>,
    /// `SY_OIDC_AUDIENCES`: accepted `aud` of a raw access token; defaults to the client id.
    pub audiences: Vec<String>,
    /// `SY_OIDC_TENANT_ID`: when set, a raw access token's `tid` must equal it.
    pub tenant_id: Option<String>,
}

/// Not `PartialEq`/`Eq`: [`Secret`] deliberately implements neither (see its own module doc), so
/// deriving here would require it to. Nothing in this crate compares two `Config`s for equality.
#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: String,
    pub host: String,
    pub port: u16,
    /// Public origin this server is reached at. It is the OAuth issuer and the base for the
    /// `.well-known` metadata documents, so a wrong value breaks discovery rather than
    /// degrading it gracefully.
    pub base_url: String,
    pub run_retention_days: u32,
    /// `SY_TRIGGER_RETENTION_DAYS` (default 7, `0` keeps forever): finished hook deliveries and
    /// schedule firings older than this are deleted — and with a delivery its dedupe (Fáze 3).
    pub trigger_retention_days: u32,
    /// `SY_RUN_MAX_DURATION` (seconds, default 300): the server's watchdog — no run lives
    /// longer, whatever its `wall_clock` (design §4, roadmap 2d T8).
    pub run_max_duration: Duration,
    /// `SY_API_MAX_WAIT` (seconds, default 120): the ceiling of `?wait=` on `/api/v1`.
    pub api_max_wait: Duration,
    /// Let the SSRF guard accept loopback upstreams. False everywhere except integration
    /// tests, whose fixture server is a real listener on 127.0.0.1.
    pub allow_loopback_upstream: bool,
    pub session_ttl: Duration,
    /// `SY_PERMS_TTL_HOURS` (default 168 = 7 days): how long an OIDC user's permission snapshot
    /// stays valid without a successful refresh from the IdP (design §3).
    pub perms_ttl: Duration,
    /// `SY_PASSWORD_LOGIN`: the local password form, for development and tests only (roadmap
    /// O1). Off by default; OIDC is the production login.
    pub password_login: bool,
    /// `SY_APPROVAL_FOUR_EYES` (default off): no author of a change set may approve it
    /// (approvals.md "čtyři oči").
    pub approval_four_eyes: bool,
    pub max_request_bytes: usize,
    /// `None` when no provider is configured. `switchyard serve` refuses to start with neither
    /// this nor `password_login`; the router itself builds either way, for tests.
    pub oidc: Option<OidcConfig>,
    /// `SY_STATE_MAX_VALUE_BYTES` / `SY_STATE_MAX_KEYS` / `SY_STATE_MAX_COMPARES`.
    pub state: StateLimits,
    /// `SY_SECRET_KEYS`, required: every secret column is sealed with it (identity §8).
    pub keyring: Keyring,
    /// `SY_FEDERATED_TOKEN_FILE` (default `AZURE_FEDERATED_TOKEN_FILE`): the projected workload
    /// identity token a `federated` external app authenticates with.
    pub federated_token_file: Option<std::path::PathBuf>,
    /// `SY_COMMAND_MAX_DURATION` / `SY_COMMAND_MAX_OUTPUT_BYTES`: the ceilings over every
    /// command (Fáze 4); the rest of `CommandConfig` is the runner daemon's.
    pub commands: crate::exec::CommandConfig,
    /// `SY_PERSONAL_RUNNERS` and `SY_RUNNER_*` (Fáze 6).
    pub runners: crate::runner::RunnerConfig,
    /// `SY_AGENT_*` (Fáze 7).
    pub agents: crate::agent::config::AgentConfig,
    /// `SY_METRICS_TOKEN`: the bearer `/metrics` asks for; unset, `/metrics` is not served.
    pub metrics_token: Option<crate::secret::Secret>,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        dotenvy::dotenv().ok();
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let get = |k: &str| get(k).filter(|v| !v.trim().is_empty());
        let host = get("SY_HOST").unwrap_or_else(|| "127.0.0.1".into());
        let port = parse_or(get("SY_PORT"), 8080, "SY_PORT")?;
        let base_url = get("SY_BASE_URL")
            .map(|v| v.trim_end_matches('/').to_string())
            .unwrap_or_else(|| format!("http://{host}:{port}"));
        let oidc = build_oidc_config(&get, &base_url)?;
        let cfg = Self {
            database_url: get("DATABASE_URL").context("DATABASE_URL must be set")?,
            base_url,
            host,
            port,
            run_retention_days: parse_or(
                get("SY_RUN_RETENTION_DAYS"),
                30,
                "SY_RUN_RETENTION_DAYS",
            )?,
            trigger_retention_days: parse_or(
                get("SY_TRIGGER_RETENTION_DAYS"),
                7,
                "SY_TRIGGER_RETENTION_DAYS",
            )?,
            run_max_duration: run_max_duration(get("SY_RUN_MAX_DURATION"))?,
            api_max_wait: Duration::from_secs(parse_or(
                get("SY_API_MAX_WAIT"),
                120,
                "SY_API_MAX_WAIT",
            )?),
            allow_loopback_upstream: parse_bool(get("SY_ALLOW_LOOPBACK_UPSTREAM"))?,
            session_ttl: Duration::from_secs(
                60 * 60
                    * parse_or::<u64>(get("SY_SESSION_TTL_HOURS"), 720, "SY_SESSION_TTL_HOURS")?,
            ),
            perms_ttl: Duration::from_secs(
                60 * 60 * parse_or::<u64>(get("SY_PERMS_TTL_HOURS"), 168, "SY_PERMS_TTL_HOURS")?,
            ),
            password_login: parse_bool(get("SY_PASSWORD_LOGIN"))?,
            approval_four_eyes: parse_bool(get("SY_APPROVAL_FOUR_EYES"))?,
            max_request_bytes: parse_or(
                get("SY_MAX_REQUEST_BYTES"),
                1024 * 1024,
                "SY_MAX_REQUEST_BYTES",
            )?,
            oidc,
            metrics_token: get("SY_METRICS_TOKEN").map(crate::secret::Secret::from_raw),
            state: state_limits(&get)?,
            keyring: Keyring::parse(&get("SY_SECRET_KEYS").context(
                "SY_SECRET_KEYS must be set (kid:base64 of 32 random bytes, e.g. \
                 `k1:$(openssl rand -base64 32)`)",
            )?)
            .context("parsing SY_SECRET_KEYS")?,
            federated_token_file: get("SY_FEDERATED_TOKEN_FILE")
                .or_else(|| get("AZURE_FEDERATED_TOKEN_FILE"))
                .map(std::path::PathBuf::from),
            commands: crate::exec::CommandConfig::from_lookup(&get)?,
            runners: crate::runner::RunnerConfig::from_lookup(&get)?,
            agents: crate::agent::config::AgentConfig::from_lookup(&get)?,
        };
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<()> {
        if !self.base_url.starts_with("http://") && !self.base_url.starts_with("https://") {
            bail!(
                "SY_BASE_URL must start with http:// or https://, got {:?}",
                self.base_url
            );
        }
        Ok(())
    }

    /// A complete, valid configuration for tests: every field at its production default except
    /// `password_login`, which is on because test users are password accounts (inert with it
    /// off), no OIDC provider, a placeholder database URL. Tests override what they care about with
    /// struct-update syntax (`Config { base_url: .., ..Config::for_tests() }`), so adding a
    /// field touches this one place rather than every test that builds a `Config`.
    #[doc(hidden)]
    pub fn for_tests() -> Self {
        Self {
            database_url: "postgres://unused/unused".into(),
            host: "127.0.0.1".into(),
            port: 8080,
            base_url: "http://127.0.0.1:8080".into(),
            run_retention_days: 30,
            trigger_retention_days: 7,
            run_max_duration: Duration::from_secs(300),
            api_max_wait: Duration::from_secs(120),
            allow_loopback_upstream: false,
            session_ttl: Duration::from_secs(3600),
            perms_ttl: Duration::from_secs(7 * 24 * 3600),
            password_login: true,
            approval_four_eyes: false,
            max_request_bytes: 1024 * 1024,
            oidc: None,
            state: StateLimits::default(),
            keyring: Keyring::for_tests(),
            federated_token_file: None,
            commands: Default::default(),
            runners: Default::default(),
            agents: Default::default(),
            metrics_token: None,
        }
    }

    pub fn bind_addr(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    /// Log the resolved configuration at startup. Deliberately exhaustive — a config surprise
    /// is far cheaper to diagnose from one line than from a reproduction.
    pub fn log_summary(&self) {
        tracing::info!(
            database_url = %redact_db_url(&self.database_url),
            bind = %self.bind_addr(),
            base_url = %self.base_url,
            password_login = self.password_login,
            oidc_configured = self.oidc.is_some(),
            active_secret_key = self.keyring.active_kid(),
            run_retention_days = self.run_retention_days,
            trigger_retention_days = self.trigger_retention_days,
            run_max_duration_s = self.run_max_duration.as_secs(),
            api_max_wait_s = self.api_max_wait.as_secs(),
            allow_loopback_upstream = self.allow_loopback_upstream,
            personal_runners = self.runners.personal,
            runner_lease_ttl_s = self.runners.lease_ttl.as_secs(),
            "configuration"
        );
        if self.allow_loopback_upstream {
            tracing::warn!(
                "SY_ALLOW_LOOPBACK_UPSTREAM is on — the SSRF guard accepts loopback upstreams"
            );
        }
        match &self.oidc {
            Some(oidc) => tracing::info!(issuer = %oidc.issuer, "OIDC login provider configured"),
            None => tracing::warn!("no OIDC provider configured (SY_OIDC_ISSUER/CLIENT_ID/SECRET)"),
        }
        if self.password_login {
            tracing::warn!(
                "SY_PASSWORD_LOGIN is on — local password login is for development only"
            );
        }
    }
}

/// Builds [`OidcConfig`] from the same testable `get` indirection [`Config::from_lookup`] uses
/// for everything else. All three of `SY_OIDC_ISSUER`/`SY_OIDC_CLIENT_ID`/
/// `SY_OIDC_CLIENT_SECRET` or none — a partially configured provider is a startup error, being
/// much more likely a typo than an intentional choice.
fn build_oidc_config(
    get: &impl Fn(&str) -> Option<String>,
    base_url: &str,
) -> Result<Option<OidcConfig>> {
    let issuer = get("SY_OIDC_ISSUER");
    let client_id = get("SY_OIDC_CLIENT_ID");
    let client_secret = get("SY_OIDC_CLIENT_SECRET");
    match (issuer, client_id, client_secret) {
        (None, None, None) => Ok(None),
        (Some(issuer), Some(client_id), Some(client_secret)) => {
            // The ID token is trusted without a signature check (OIDC Core §3.1.3.7), which
            // is only sound over TLS: its claims are the user's permissions.
            if !is_tls_or_loopback(&issuer) {
                bail!(
                    "SY_OIDC_ISSUER must be an https:// URL (plain http only for a loopback \
                     host), got {issuer:?}"
                );
            }
            Ok(Some(OidcConfig {
                issuer: issuer.trim_end_matches('/').to_string(),
                client_secret: Secret::from_raw(client_secret),
                redirect_uri: format!("{base_url}/login/oidc/callback"),
                perms_claim: get("SY_OIDC_PERMS_CLAIM").unwrap_or_else(|| "perms".into()),
                extra_scopes: get("SY_OIDC_EXTRA_SCOPES")
                    .map(|v| v.split_whitespace().map(str::to_owned).collect())
                    .unwrap_or_default(),
                allowed_clients: list(get("SY_OIDC_ALLOWED_CLIENTS")),
                audiences: match list(get("SY_OIDC_AUDIENCES")) {
                    a if a.is_empty() => vec![client_id.clone()],
                    a => a,
                },
                tenant_id: get("SY_OIDC_TENANT_ID"),
                client_id,
            }))
        }
        _ => bail!(
            "SY_OIDC_ISSUER, SY_OIDC_CLIENT_ID and SY_OIDC_CLIENT_SECRET must be set \
             together or not at all"
        ),
    }
}

/// True for an `https` URL, or a plain `http` one to a loopback host (`localhost`,
/// `127.0.0.0/8`, `::1`) — the test IdP and local development.
pub fn is_tls_or_loopback(raw: &str) -> bool {
    let Ok(u) = url::Url::parse(raw) else {
        return false;
    };
    match u.scheme() {
        "https" => true,
        "http" => match u.host() {
            Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        },
        _ => false,
    }
}

/// A comma-separated list, trimmed, empties dropped.
fn list(v: Option<String>) -> Vec<String> {
    v.map(|v| {
        v.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    })
    .unwrap_or_default()
}

/// Replace the password in a Postgres DSN with `***`. Returns the input unchanged when it does
/// not parse as a URL — a malformed DSN is about to fail loudly anyway, and guessing at its
/// structure risks printing the very thing we are hiding.
pub fn redact_db_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let Some((creds, tail)) = rest.split_once('@') else {
        return url.to_string();
    };
    match creds.split_once(':') {
        Some((user, _)) => format!("{scheme}://{user}:***@{tail}"),
        None => format!("{scheme}://{creds}@{tail}"),
    }
}

/// `SY_STATE_*` limits for the script state store, each falling back to [`StateLimits::default`].
fn state_limits(get: &impl Fn(&str) -> Option<String>) -> Result<StateLimits> {
    let d = StateLimits::default();
    Ok(StateLimits {
        max_value_bytes: parse_or(
            get("SY_STATE_MAX_VALUE_BYTES"),
            d.max_value_bytes,
            "SY_STATE_MAX_VALUE_BYTES",
        )?,
        max_keys: parse_or(get("SY_STATE_MAX_KEYS"), d.max_keys, "SY_STATE_MAX_KEYS")?,
        max_compares: parse_or(
            get("SY_STATE_MAX_COMPARES"),
            d.max_compares,
            "SY_STATE_MAX_COMPARES",
        )?,
    })
}

/// An empty value falls back to the default; a malformed one is an error. A typo must never
/// silently become the default — that is how a production box ends up on a dev setting.
fn parse_or<T>(v: Option<String>, default: T, key: &str) -> Result<T>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    match v {
        None => Ok(default),
        Some(s) => s
            .parse()
            .map_err(|e| anyhow::anyhow!("{key} must be a number: {e}")),
    }
}

/// `0` would end every run `timed_out` the moment it starts — the whole data plane off, with no
/// error anywhere — so it is refused rather than read as a limit.
fn run_max_duration(v: Option<String>) -> Result<Duration> {
    match parse_or::<u64>(v, 300, "SY_RUN_MAX_DURATION")? {
        0 => bail!("SY_RUN_MAX_DURATION must be at least 1 second"),
        secs => Ok(Duration::from_secs(secs)),
    }
}

fn parse_bool(v: Option<String>) -> Result<bool> {
    Ok(matches!(
        v.as_deref().map(str::trim),
        Some("1" | "true" | "TRUE" | "yes" | "on")
    ))
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
