//! The daemon's settings (roadmap Fáze 6): `SY_RUNNER_SERVER` (the server's base URL; `https`,
//! or `http` for a loopback server only), `SY_RUNNER_TOKEN_FILE` (default
//! `$XDG_CONFIG_HOME/switchyard-runner/token`, refused when the group or others can read it),
//! and the local executor's `SY_RUNNER_CAPACITY` / `SY_RUNNER_WORKDIR` / `SY_RUNNER_MEMORY_BYTES`
//! / `SY_RUNNER_MAX_FILE_BYTES` / `SY_RUNNER_GIT` / `SY_RUNNER_AGENT_MEMORY_BYTES` /
//! `SY_COMMAND_MAX_*` (`exec::CommandConfig`), and the agent CLI's `SY_RUNNER_CLAUDE` /
//! `SY_RUNNER_CLAUDE_CONFIG_DIR` (Fáze 7). No database, no server configuration, no Claude
//! credential (Rozhodnutí 7/Q2: the operator logs the CLI in; `ANTHROPIC_API_KEY` /
//! `CLAUDE_CODE_OAUTH_TOKEN` of the daemon's own environment pass through to the CLI).

use std::path::PathBuf;

use anyhow::{Context, Result, bail};

use crate::agent::runtime::{ClaudeConfig, claude_code_passthrough};
use crate::config::LoggedUrl;
use crate::exec::CommandConfig;
use crate::secret::Secret;

#[derive(Debug, Clone)]
pub struct DaemonConfig {
    /// `ws(s)://…/runner/connect`.
    pub connect_url: url::Url,
    pub token_file: PathBuf,
    pub exec: CommandConfig,
    pub claude: ClaudeConfig,
    /// The daemon's `$HOME` (only for the startup check of the CLI's login, `claude_check`).
    pub home: Option<PathBuf>,
}

/// A runner's server, parsed and checked once: its HTTP base (what an agent's `.mcp.json` points
/// at) and the `ws(s)://…/runner/connect` URL derived from it.
#[derive(Debug, Clone)]
pub struct ServerUrls {
    pub base: url::Url,
    pub connect: url::Url,
}

/// A daemon's server (`key`, e.g. `SY_RUNNER_SERVER`): `https` → `wss`, `http` only on loopback.
pub fn server_urls(key: &str, server: &str) -> Result<ServerUrls> {
    checked_urls(key, parse_server(key, server)?)
}

/// [`server_urls`] over an already parsed base.
fn checked_urls(key: &str, base: url::Url) -> Result<ServerUrls> {
    let scheme = match base.scheme() {
        "https" => "wss",
        "http" if crate::config::is_tls_or_loopback(base.as_str()) => "ws",
        "http" => bail!("{key} must be https:// (http:// only for a loopback server)"),
        _ => bail!("{key} must be an https:// URL (http:// only for a loopback server)"),
    };
    let connect = ws_url(key, &base, scheme)?;
    Ok(ServerUrls { base, connect })
}

/// The connect URL of a daemon's `SY_RUNNER_SERVER` (see [`server_urls`]).
pub fn connect_url(server: &str) -> Result<url::Url> {
    server_urls("SY_RUNNER_SERVER", server).map(|s| s.connect)
}

/// A k8s Job's runner's server (`switchyard-runner job`, Rozhodnutí 9; `key` is the variable it
/// came from): like [`server_urls`], and `http` also to an in-cluster Service (`*.svc`,
/// `*.svc.cluster.local`) — the operator's opt-in through `SY_K8S_SERVER_URL`; the NetworkPolicy
/// guards that hop.
pub fn job_server_urls(key: &str, server: &str) -> Result<ServerUrls> {
    let base = parse_server(key, server)?;
    let in_cluster = base.scheme() == "http"
        && matches!(base.host(), Some(url::Host::Domain(d))
            if d.ends_with(".svc") || d.ends_with(".svc.cluster.local"));
    if !in_cluster {
        return checked_urls(key, base);
    }
    let connect = ws_url(key, &base, "ws")?;
    Ok(ServerUrls { base, connect })
}

/// The server's base URL, refused with credentials in it (it is logged and `Debug`-printed:
/// [`LoggedUrl`]); an error names `key`, never the value or a part of it.
fn parse_server(key: &str, server: &str) -> Result<url::Url> {
    let server = LoggedUrl::new(key, server.trim_end_matches('/'))?;
    url::Url::parse(&server).with_context(|| format!("{key} is not a URL"))
}

/// `base` with `scheme` and `{path}/runner/connect`, no query.
fn ws_url(key: &str, base: &url::Url, scheme: &str) -> Result<url::Url> {
    let mut url = base.clone();
    url.set_scheme(scheme)
        .map_err(|()| anyhow::anyhow!("{key}: cannot derive the {scheme}:// connect URL"))?;
    url.set_path(&format!(
        "{}/runner/connect",
        base.path().trim_end_matches('/')
    ));
    url.set_query(None);
    Ok(url)
}

/// The agent CLI's settings (`SY_RUNNER_CLAUDE`, `SY_RUNNER_CLAUDE_CONFIG_DIR`, the passed-through
/// Claude credential) for a server at `server` — the daemon's and a k8s job's alike.
pub fn claude_config(
    get: &impl Fn(&str) -> Option<String>,
    server: url::Url,
) -> Result<ClaudeConfig> {
    let program = get("SY_RUNNER_CLAUDE").unwrap_or_else(|| "/usr/local/bin/claude".into());
    let program = PathBuf::from(&program);
    if !program.is_absolute() {
        bail!("SY_RUNNER_CLAUDE must be an absolute path");
    }
    let config_dir = get("SY_RUNNER_CLAUDE_CONFIG_DIR").map(PathBuf::from);
    if config_dir.as_ref().is_some_and(|d| !d.is_absolute()) {
        bail!("SY_RUNNER_CLAUDE_CONFIG_DIR must be an absolute path");
    }
    let passthrough = claude_code_passthrough()
        .iter()
        .filter_map(|k| get(k).map(|v| ((*k).to_owned(), Secret::from_raw(v))))
        .collect();
    Ok(ClaudeConfig {
        program,
        server,
        config_dir,
        passthrough,
    })
}

fn default_token_file(get: &impl Fn(&str) -> Option<String>) -> Result<PathBuf> {
    let base = match get("XDG_CONFIG_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => {
            PathBuf::from(get("HOME").context("set SY_RUNNER_TOKEN_FILE or HOME")?).join(".config")
        }
    };
    Ok(base.join("switchyard-runner").join("token"))
}

impl DaemonConfig {
    /// From the environment, with the command line's `server` / `token_file` first.
    pub fn from_lookup(
        get: impl Fn(&str) -> Option<String>,
        server: Option<String>,
        token_file: Option<PathBuf>,
    ) -> Result<Self> {
        let get = |k: &str| get(k).filter(|v| !v.trim().is_empty());
        let server = server
            .or_else(|| get("SY_RUNNER_SERVER"))
            .context("set SY_RUNNER_SERVER (or --server) to the switchyard server's URL")?;
        let token_file = match token_file.or_else(|| get("SY_RUNNER_TOKEN_FILE").map(PathBuf::from))
        {
            Some(p) => p,
            None => default_token_file(&get)?,
        };
        let urls = server_urls("SY_RUNNER_SERVER", &server)?;
        Ok(Self {
            connect_url: urls.connect,
            token_file,
            exec: CommandConfig::from_lookup(&get)?,
            claude: claude_config(&get, urls.base)?,
            home: get("HOME").map(PathBuf::from),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_connect_url_is_derived_and_plain_http_only_on_loopback() {
        assert_eq!(
            connect_url("https://sy.example.com/").unwrap().as_str(),
            "wss://sy.example.com/runner/connect"
        );
        assert_eq!(
            connect_url("http://127.0.0.1:8080").unwrap().as_str(),
            "ws://127.0.0.1:8080/runner/connect"
        );
        assert_eq!(
            connect_url("https://h/base/").unwrap().as_str(),
            "wss://h/base/runner/connect"
        );
        assert!(connect_url("http://sy.example.com").is_err());
        assert!(connect_url("ftp://x").is_err());
    }

    #[test]
    fn a_job_may_use_plain_http_to_an_in_cluster_service_only() {
        let job_connect_url = |s: &str| job_server_urls("SY_K8S_SERVER_URL", s).map(|u| u.connect);
        assert_eq!(
            job_connect_url("http://switchyard.switchyard.svc:8080")
                .unwrap()
                .as_str(),
            "ws://switchyard.switchyard.svc:8080/runner/connect"
        );
        assert_eq!(
            job_connect_url("http://sy.ns.svc.cluster.local")
                .unwrap()
                .as_str(),
            "ws://sy.ns.svc.cluster.local/runner/connect"
        );
        assert_eq!(
            job_connect_url("https://sy.example.com").unwrap().as_str(),
            "wss://sy.example.com/runner/connect"
        );
        assert!(job_connect_url("http://sy.example.com").is_err());
        assert!(job_connect_url("http://svc.example.com").is_err());
        assert!(
            connect_url("http://sy.ns.svc").is_err(),
            "a daemon: loopback only"
        );
    }

    #[test]
    fn debug_never_prints_the_claude_login_and_a_server_url_has_no_credentials() {
        let env = std::collections::BTreeMap::from([
            ("SY_RUNNER_SERVER", "https://sy.example.com"),
            ("HOME", "/home/runner"),
            ("ANTHROPIC_API_KEY", "sk-hunter2"),
            ("HTTPS_PROXY", "http://u:proxy-hunter2@proxy:3128"),
        ]);
        let get = |k: &str| env.get(k).map(|v| (*v).to_owned());
        let cfg = DaemonConfig::from_lookup(get, None, None).unwrap();
        let out = format!("{cfg:?}");
        assert!(!out.contains("hunter2"), "{out}");
        let e =
            DaemonConfig::from_lookup(get, Some("https://u:hunter2@sy.example.com".into()), None)
                .unwrap_err();
        assert!(!format!("{e:#}").contains("hunter2"));
        assert!(job_server_urls("SY_X", "http://u:hunter2@sy.ns.svc").is_err());
        for raw in ["https://u:pa/hunter2@sy", "http://u:pa?hunter2@sy.ns.svc"] {
            let e = job_server_urls("SY_X", raw).unwrap_err();
            assert!(!format!("{e:#}").contains("hunter2"), "{raw}: {e:#}");
        }
        let e = server_urls("SY_X", "https://sy:99999/x").unwrap_err();
        assert!(!format!("{e:#}").contains("99999"), "{e:#}");
        // #59: an unsupported scheme is not echoed either.
        let e = server_urls("SY_X", "hunter2://sy.example.com").unwrap_err();
        assert!(!format!("{e:#}").contains("hunter2"), "{e:#}");
        assert!(format!("{e:#}").contains("SY_X"), "{e:#}");
    }

    #[test]
    fn errors_name_the_variable_they_came_from() {
        let e = job_server_urls("SY_K8S_SERVER_URL", "http://sy.example.com").unwrap_err();
        assert!(format!("{e:#}").contains("SY_K8S_SERVER_URL"), "{e:#}");
        let e = job_server_urls("SY_K8S_SERVER_URL", "not a url").unwrap_err();
        assert!(format!("{e:#}").contains("SY_K8S_SERVER_URL"), "{e:#}");
        assert!(!format!("{e:#}").contains("SY_RUNNER_SERVER"), "{e:#}");
        let urls = job_server_urls("SY_RUNNER_SERVER", "https://sy.example.com/base/").unwrap();
        assert_eq!(urls.base.as_str(), "https://sy.example.com/base");
        assert_eq!(
            urls.connect.as_str(),
            "wss://sy.example.com/base/runner/connect"
        );
    }
}
