//! The daemon's settings (roadmap Fáze 6): `SY_RUNNER_SERVER` (the server's base URL; `https`,
//! or `http` for a loopback server only), `SY_RUNNER_TOKEN_FILE` (default
//! `$XDG_CONFIG_HOME/switchyard-runner/token`, refused when the group or others can read it),
//! and the local executor's `SY_RUNNER_CAPACITY` / `SY_RUNNER_WORKDIR` / `SY_RUNNER_MEMORY_BYTES`
//! / `SY_RUNNER_MAX_FILE_BYTES` / `SY_COMMAND_MAX_*` (`exec::CommandConfig`). No database, no
//! server configuration.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};

use crate::exec::CommandConfig;

#[derive(Debug, Clone)]
pub struct DaemonConfig {
    /// `ws(s)://…/runner/connect`.
    pub connect_url: url::Url,
    pub token_file: PathBuf,
    pub exec: CommandConfig,
}

/// The connect URL of a server base URL: `https` → `wss`, `http` only on loopback.
pub fn connect_url(server: &str) -> Result<url::Url> {
    let base = url::Url::parse(server.trim_end_matches('/'))
        .with_context(|| format!("SY_RUNNER_SERVER {server:?} is not a URL"))?;
    let scheme = match base.scheme() {
        "https" => "wss",
        "http" => {
            let loopback = match base.host() {
                Some(url::Host::Domain(d)) => d == "localhost",
                Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                None => false,
            };
            if !loopback {
                bail!("SY_RUNNER_SERVER must be https:// (http:// only for a loopback server)");
            }
            "ws"
        }
        other => bail!("SY_RUNNER_SERVER: unsupported scheme {other:?}"),
    };
    let mut url = base.clone();
    url.set_scheme(scheme)
        .map_err(|()| anyhow::anyhow!("SY_RUNNER_SERVER: cannot switch to {scheme}"))?;
    let path = format!("{}/runner/connect", base.path().trim_end_matches('/'));
    url.set_path(&path);
    url.set_query(None);
    Ok(url)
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
        Ok(Self {
            connect_url: connect_url(&server)?,
            token_file,
            exec: CommandConfig::from_lookup(&get)?,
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
}
