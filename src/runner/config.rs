//! The server's runner settings (roadmap Fáze 6): `SY_PERSONAL_RUNNERS`,
//! `SY_RUNNER_HEARTBEAT_SECS`, `SY_RUNNER_LEASE_TTL_SECS`, `SY_RUNNER_TOKEN_TTL_DAYS`, and the
//! k8s pool's `SY_K8S_*` (Fáze 9, `k8s::K8sConfig`). Parsed
//! through `Config`'s `get`; the daemon's own settings are `runner::daemon::DaemonConfig`.

use std::time::Duration;

use anyhow::{Result, bail};

#[derive(Debug, Clone)]
pub struct RunnerConfig {
    /// `SY_PERSONAL_RUNNERS` (default on, Rozhodnutí 6/O5): users may register runners of their
    /// own and personal commands run on them. Off: no registration, no connection, a personal
    /// command fails `runners_disabled`.
    pub personal: bool,
    /// `SY_RUNNER_HEARTBEAT_SECS` (default 10): how often a runner reports its leases.
    pub heartbeat: Duration,
    /// `SY_RUNNER_LEASE_TTL_SECS` (default 30, at least twice the heartbeat): a lease no
    /// heartbeat renewed for this long is lost (`interrupted`, `runner_lost`); a connection
    /// silent this long is closed.
    pub lease_ttl: Duration,
    /// `SY_RUNNER_TOKEN_TTL_DAYS` (default 90): a runner token's sliding lifetime; a connected
    /// runner renews it over its WebSocket past half of it (Rozhodnutí 6/O3).
    pub token_ttl: Duration,
    /// `SY_K8S_*` (Fáze 9): the one k8s pool; `None` without `SY_K8S_NAMESPACE`.
    pub k8s: Option<crate::k8s::K8sConfig>,
}

impl Default for RunnerConfig {
    fn default() -> Self {
        Self {
            personal: true,
            heartbeat: Duration::from_secs(10),
            lease_ttl: Duration::from_secs(30),
            token_ttl: Duration::from_secs(90 * 86_400),
            k8s: None,
        }
    }
}

impl RunnerConfig {
    pub fn from_lookup(get: &impl Fn(&str) -> Option<String>) -> Result<Self> {
        let d = Self::default();
        let num = |key: &str, default: u64| -> Result<u64> {
            match get(key) {
                None => Ok(default),
                Some(v) => v
                    .trim()
                    .parse()
                    .map_err(|e| anyhow::anyhow!("{key} must be a number: {e}")),
            }
        };
        let personal = match get("SY_PERSONAL_RUNNERS").as_deref().map(str::trim) {
            None => d.personal,
            Some("true" | "1") => true,
            Some("false" | "0") => false,
            Some(other) => bail!("SY_PERSONAL_RUNNERS must be true or false, got {other:?}"),
        };
        let heartbeat = num("SY_RUNNER_HEARTBEAT_SECS", d.heartbeat.as_secs())?;
        let lease_ttl = num("SY_RUNNER_LEASE_TTL_SECS", d.lease_ttl.as_secs())?;
        if heartbeat == 0 || lease_ttl < 2 * heartbeat {
            bail!("SY_RUNNER_LEASE_TTL_SECS must be at least twice SY_RUNNER_HEARTBEAT_SECS (> 0)");
        }
        let days = num("SY_RUNNER_TOKEN_TTL_DAYS", 90)?;
        if !(1..=3650).contains(&days) {
            bail!("SY_RUNNER_TOKEN_TTL_DAYS must be between 1 and 3650");
        }
        Ok(Self {
            personal,
            heartbeat: Duration::from_secs(heartbeat),
            lease_ttl: Duration::from_secs(lease_ttl),
            token_ttl: Duration::from_secs(days * 86_400),
            k8s: crate::k8s::K8sConfig::from_lookup(get)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(pairs: &[(&str, &str)]) -> Result<RunnerConfig> {
        let map: std::collections::BTreeMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        RunnerConfig::from_lookup(&|k| map.get(k).cloned())
    }

    #[test]
    fn defaults_and_bounds() {
        let c = parse(&[]).unwrap();
        assert!(c.personal);
        assert_eq!(c.lease_ttl, Duration::from_secs(30));
        assert!(!parse(&[("SY_PERSONAL_RUNNERS", "false")]).unwrap().personal);
        assert!(parse(&[("SY_PERSONAL_RUNNERS", "maybe")]).is_err());
        assert!(parse(&[("SY_RUNNER_HEARTBEAT_SECS", "20")]).is_err());
        assert!(parse(&[("SY_RUNNER_TOKEN_TTL_DAYS", "0")]).is_err());
    }
}
