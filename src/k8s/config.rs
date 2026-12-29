//! The k8s pool's settings (roadmap Fáze 9, Rozhodnutí 9: one global pool from the environment).
//! `SY_K8S_NAMESPACE` turns it on; unset, no pool exists and a definition with `runner.image`
//! fails `k8s_disabled` at start. Parsed through `Config`'s `get` (`RunnerConfig::k8s`).

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Result, bail};

use crate::config::LoggedUrl;

/// In-cluster defaults of the API's address and the server's ServiceAccount credentials.
pub const IN_CLUSTER_API: &str = "https://kubernetes.default.svc";
const SA_DIR: &str = "/var/run/secrets/kubernetes.io/serviceaccount";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct K8sConfig {
    /// `SY_K8S_NAMESPACE`: where Jobs and their token Secrets are created (a dedicated one).
    pub namespace: String,
    /// `SY_K8S_RUNNER_IMAGE` (default `ghcr.io/xmiksay/switchyard-runner:{VERSION}`): the init
    /// container that installs the static runner.
    pub runner_image: String,
    /// `SY_K8S_SERVER_URL` (default `SY_BASE_URL`): where a pod connects (WebSocket and the
    /// agent's MCP); `http://<svc>.svc[.cluster.local]` is the in-cluster opt-in.
    pub server_url: Option<LoggedUrl>,
    /// `SY_K8S_JOB_SERVICE_ACCOUNT` (default `switchyard-job`): the pods' ServiceAccount.
    pub job_service_account: String,
    /// `SY_K8S_CLAUDE_SECRET`: a Secret the operator made with `ANTHROPIC_API_KEY` /
    /// `CLAUDE_CODE_OAUTH_TOKEN`, mounted (`envFrom`) into agent Jobs only; never read here.
    pub claude_secret: Option<String>,
    /// `SY_K8S_IMAGE_PULL_SECRETS`: comma-separated Secret names.
    pub image_pull_secrets: Vec<String>,
    /// `SY_K8S_START_TIMEOUT_SECS` (default 300): from creating the Job to the pod's `hello`.
    pub start_timeout: Duration,
    /// `SY_K8S_CAPACITY` (default 4, 1–64): Jobs at once.
    pub capacity: usize,
    /// `SY_K8S_CPU` / `SY_K8S_MEMORY` / `SY_K8S_EPHEMERAL_STORAGE` (defaults `1`, `2Gi`,
    /// `4Gi`): each pod's requests = limits, except that the last is the work volume's size
    /// limit and the pod's ephemeral-storage gets the fixed volumes and headroom on top
    /// (`spec::pod_ephemeral_storage`).
    pub cpu: String,
    pub memory: String,
    pub ephemeral_storage: String,
    /// `SY_K8S_API_URL` / `SY_K8S_TOKEN_FILE` / `SY_K8S_CA_FILE` (defaults in-cluster).
    pub api_url: LoggedUrl,
    pub token_file: PathBuf,
    pub ca_file: PathBuf,
}

impl K8sConfig {
    /// `None` when `SY_K8S_NAMESPACE` is unset.
    pub fn from_lookup(get: &impl Fn(&str) -> Option<String>) -> Result<Option<Self>> {
        let Some(namespace) = get("SY_K8S_NAMESPACE").map(|v| v.trim().to_owned()) else {
            return Ok(None);
        };
        if !is_dns_label(&namespace) {
            bail!("SY_K8S_NAMESPACE {namespace:?} is not a namespace name");
        }
        let text = |k: &str, default: &str| {
            get(k).map_or_else(|| default.to_owned(), |v| v.trim().to_owned())
        };
        let num = |key: &str, default: u64| -> Result<u64> {
            match get(key) {
                None => Ok(default),
                Some(v) => v
                    .trim()
                    .parse()
                    .map_err(|e| anyhow::anyhow!("{key} must be a number: {e}")),
            }
        };
        let capacity = num("SY_K8S_CAPACITY", 4)?;
        if !(1..=64).contains(&capacity) {
            bail!("SY_K8S_CAPACITY must be between 1 and 64");
        }
        let start = num("SY_K8S_START_TIMEOUT_SECS", 300)?;
        if !(10..=3600).contains(&start) {
            bail!("SY_K8S_START_TIMEOUT_SECS must be between 10 and 3600");
        }
        let (cpu, memory, ephemeral_storage) = (
            text("SY_K8S_CPU", "1"),
            text("SY_K8S_MEMORY", "2Gi"),
            text("SY_K8S_EPHEMERAL_STORAGE", "4Gi"),
        );
        for (key, q) in [
            ("SY_K8S_CPU", &cpu),
            ("SY_K8S_MEMORY", &memory),
            ("SY_K8S_EPHEMERAL_STORAGE", &ephemeral_storage),
        ] {
            if !is_quantity(q) {
                bail!("{key} {q:?} is not a Kubernetes quantity");
            }
        }
        if quantity_mib(&ephemeral_storage).is_none_or(|m| m == 0) {
            bail!("SY_K8S_EPHEMERAL_STORAGE must be at least 1 byte");
        }
        let names = |k: &str| -> Result<Vec<String>> {
            let list: Vec<String> = get(k)
                .unwrap_or_default()
                .split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            match list.iter().find(|n| !is_dns_subdomain(n)) {
                Some(bad) => bail!("{k}: {bad:?} is not a Kubernetes object name"),
                None => Ok(list),
            }
        };
        let job_service_account = text("SY_K8S_JOB_SERVICE_ACCOUNT", "switchyard-job");
        let claude_secret = names("SY_K8S_CLAUDE_SECRET")?.into_iter().next();
        if !is_dns_subdomain(&job_service_account) {
            bail!("SY_K8S_JOB_SERVICE_ACCOUNT {job_service_account:?} is not an object name");
        }
        let runner_image = text(
            "SY_K8S_RUNNER_IMAGE",
            &format!(
                "ghcr.io/xmiksay/switchyard-runner:{}",
                crate::version::VERSION
            ),
        );
        if let Err(e) = crate::model::runner::check_image(&runner_image) {
            bail!("SY_K8S_RUNNER_IMAGE: {e}");
        }
        let server_url = match get("SY_K8S_SERVER_URL").map(|v| v.trim().to_owned()) {
            Some(url) => {
                crate::runner::daemon::config::job_server_urls("SY_K8S_SERVER_URL", &url)?;
                Some(LoggedUrl::new("SY_K8S_SERVER_URL", url)?)
            }
            None => None,
        };
        let api_url = LoggedUrl::new("SY_K8S_API_URL", text("SY_K8S_API_URL", IN_CLUSTER_API))?;
        Ok(Some(Self {
            namespace,
            runner_image,
            server_url,
            job_service_account,
            claude_secret,
            image_pull_secrets: names("SY_K8S_IMAGE_PULL_SECRETS")?,
            start_timeout: Duration::from_secs(start),
            capacity: capacity as usize,
            cpu,
            memory,
            ephemeral_storage,
            api_url,
            token_file: PathBuf::from(text("SY_K8S_TOKEN_FILE", &format!("{SA_DIR}/token"))),
            ca_file: PathBuf::from(text("SY_K8S_CA_FILE", &format!("{SA_DIR}/ca.crt"))),
        }))
    }

    /// A configuration for tests: namespace `sy-test`, capacity `capacity`, the rest defaults.
    pub fn for_tests(capacity: usize) -> Self {
        let mut cfg =
            Self::from_lookup(&|k: &str| (k == "SY_K8S_NAMESPACE").then(|| "sy-test".to_owned()))
                .ok()
                .flatten()
                .unwrap_or_else(|| unreachable!("the test configuration parses"));
        cfg.capacity = capacity;
        cfg
    }
}

/// An RFC 1123 label (a namespace).
fn is_dns_label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 63
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

/// An RFC 1123 subdomain (a Secret, a ServiceAccount).
fn is_dns_subdomain(s: &str) -> bool {
    s.len() <= 253 && s.split('.').all(is_dns_label)
}

/// A Kubernetes quantity: a decimal with an optional SI or binary suffix (`500m`, `2Gi`, `1.5`).
pub fn is_quantity(s: &str) -> bool {
    let digits = s.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let suffix = &s[digits.len()..];
    let mut parts = digits.splitn(2, '.');
    let whole = parts.next().unwrap_or_default();
    let frac = parts.next();
    !whole.is_empty()
        && whole.bytes().all(|b| b.is_ascii_digit())
        && frac.is_none_or(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()))
        && [
            "", "m", "k", "M", "G", "T", "P", "E", "Ki", "Mi", "Gi", "Ti", "Pi", "Ei",
        ]
        .contains(&suffix)
}

/// A valid quantity (`is_quantity`) in MiB, rounded up; `None` when it is not one.
pub fn quantity_mib(s: &str) -> Option<u64> {
    if !is_quantity(s) {
        return None;
    }
    let digits = s.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let unit: f64 = match &s[digits.len()..] {
        "m" => 1e-3,
        "" => 1.0,
        "k" => 1e3,
        "M" => 1e6,
        "G" => 1e9,
        "T" => 1e12,
        "P" => 1e15,
        "E" => 1e18,
        "Ki" => 1024f64,
        "Mi" => 1024f64.powi(2),
        "Gi" => 1024f64.powi(3),
        "Ti" => 1024f64.powi(4),
        "Pi" => 1024f64.powi(5),
        "Ei" => 1024f64.powi(6),
        _ => return None,
    };
    let bytes = digits.parse::<f64>().ok()? * unit;
    // Saturating cast: anything past u64::MAX MiB is no real disk anyway.
    Some((bytes / 1024f64.powi(2)).ceil() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(pairs: &[(&str, &str)]) -> Result<Option<K8sConfig>> {
        let map: std::collections::BTreeMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        K8sConfig::from_lookup(&|k: &str| map.get(k).cloned())
    }

    #[test]
    fn urls_with_credentials_are_refused_unechoed() {
        for key in ["SY_K8S_API_URL", "SY_K8S_SERVER_URL"] {
            let e = parse(&[
                ("SY_K8S_NAMESPACE", "jobs"),
                (key, "https://u:hunter2@k8s.example.com"),
            ])
            .unwrap_err();
            assert!(!format!("{e:#}").contains("hunter2"), "{key}");
        }
    }

    #[test]
    fn unset_namespace_means_no_pool() {
        assert_eq!(parse(&[]).unwrap(), None);
    }

    #[test]
    fn defaults_and_overrides() {
        let cfg = parse(&[("SY_K8S_NAMESPACE", "switchyard-jobs")])
            .unwrap()
            .unwrap();
        assert_eq!(cfg.capacity, 4);
        assert_eq!(cfg.start_timeout, Duration::from_secs(300));
        assert_eq!(cfg.api_url.as_str(), IN_CLUSTER_API);
        assert!(
            cfg.runner_image
                .starts_with("ghcr.io/xmiksay/switchyard-runner:")
        );
        assert_eq!(cfg.job_service_account, "switchyard-job");
        assert_eq!(cfg.server_url, None);
        let cfg = parse(&[
            ("SY_K8S_NAMESPACE", "jobs"),
            ("SY_K8S_CAPACITY", "2"),
            ("SY_K8S_CPU", "500m"),
            ("SY_K8S_IMAGE_PULL_SECRETS", "a, b"),
            ("SY_K8S_SERVER_URL", "http://switchyard.switchyard.svc:8080"),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(cfg.capacity, 2);
        assert_eq!(cfg.cpu, "500m");
        assert_eq!(cfg.image_pull_secrets, ["a", "b"]);
    }

    #[test]
    fn bad_values_are_refused() {
        for pairs in [
            &[("SY_K8S_NAMESPACE", "Bad_NS")][..],
            &[("SY_K8S_NAMESPACE", "a"), ("SY_K8S_CAPACITY", "0")][..],
            &[("SY_K8S_NAMESPACE", "a"), ("SY_K8S_CAPACITY", "65")][..],
            &[("SY_K8S_NAMESPACE", "a"), ("SY_K8S_MEMORY", "2 GB")][..],
            &[("SY_K8S_NAMESPACE", "a"), ("SY_K8S_EPHEMERAL_STORAGE", "0")][..],
            &[
                ("SY_K8S_NAMESPACE", "a"),
                ("SY_K8S_START_TIMEOUT_SECS", "1"),
            ][..],
            &[("SY_K8S_NAMESPACE", "a"), ("SY_K8S_RUNNER_IMAGE", "a b")][..],
            &[
                ("SY_K8S_NAMESPACE", "a"),
                ("SY_K8S_SERVER_URL", "http://example.com"),
            ][..],
            &[
                ("SY_K8S_NAMESPACE", "a"),
                ("SY_K8S_IMAGE_PULL_SECRETS", "Bad"),
            ][..],
        ] {
            assert!(parse(pairs).is_err(), "{pairs:?}");
        }
    }

    #[test]
    fn quantities() {
        for ok in ["1", "500m", "2Gi", "1.5", "100M", "0"] {
            assert!(is_quantity(ok), "{ok}");
        }
        for bad in ["", "m", "1.", ".5", "2GB", "-1", "1 Gi", "1e3"] {
            assert!(!is_quantity(bad), "{bad}");
        }
    }

    #[test]
    fn the_test_configuration_parses() {
        assert_eq!(K8sConfig::for_tests(1).capacity, 1);
    }

    #[test]
    fn quantities_round_up_to_mib() {
        assert_eq!(quantity_mib("4Gi"), Some(4096));
        assert_eq!(quantity_mib("1G"), Some(954));
        assert_eq!(quantity_mib("1.5Gi"), Some(1536));
        assert_eq!(quantity_mib("1"), Some(1));
        assert_eq!(quantity_mib("0"), Some(0));
        assert_eq!(quantity_mib("2 GB"), None);
    }
}
