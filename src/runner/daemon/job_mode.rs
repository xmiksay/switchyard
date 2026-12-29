//! `switchyard-runner job` (roadmap Fáze 9): the runner inside a k8s Job's pod. It runs exactly
//! one lease and ends. Its one-shot token (`SY_RUNNER_JOB_TOKEN`, from the Job's Secret) is spent
//! by its `hello`, so there is no reconnect: only reaching the server is retried (for at most
//! [`CONNECT_FOR`], the pod's network may not be up yet), never a refused or broken session.
//!
//! After `welcome` the server sends the lease; it runs through the same [`jobs`](super::jobs)
//! path and [`LocalExecutor`] as the daemon's (masking, live output, `$SY_RESULT`, sessions).
//! Once its `finish` is out the runner closes and exits `0`. A `cancel`, a lost connection or
//! SIGTERM kill the job's process group and exit non-zero. No token file, no workspace sweep (the
//! work volume is an emptyDir), and non-dumpable (the binary's `job` sets it): the job's own code
//! runs as the same uid and must not read the runner's `/proc/<pid>/{environ,mem}`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use futures::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;

use crate::agent::runtime::ClaudeCode;
use crate::exec::{CommandConfig, JobExecutor, LocalExecutor};
use crate::runner::protocol::{PROTOCOL, RunnerFrame, ServerFrame};
use crate::secret::Secret;

use super::config::{claude_config, job_connect_url};
use super::{conn, jobs, queue};

/// How long reaching the server is retried.
pub const CONNECT_FOR: Duration = Duration::from_secs(30);
const WELCOME_WITHIN: Duration = Duration::from_secs(10);

/// The job runner's settings. The token is a [`Secret`], so the derived `Debug` redacts it.
#[derive(Debug)]
pub struct JobConfig {
    pub connect_url: url::Url,
    pub token: Secret,
    pub exec: CommandConfig,
    pub claude: crate::agent::runtime::ClaudeConfig,
}

impl JobConfig {
    /// `SY_RUNNER_SERVER` (`https`, `http` on loopback or to an in-cluster `*.svc`),
    /// `SY_RUNNER_JOB_TOKEN`, and the daemon's executor and Claude settings.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let get = |k: &str| get(k).filter(|v| !v.trim().is_empty());
        let server = get("SY_RUNNER_SERVER").context("set SY_RUNNER_SERVER")?;
        let token = Secret::from_raw(
            get("SY_RUNNER_JOB_TOKEN")
                .context("set SY_RUNNER_JOB_TOKEN (the Job's token Secret)")?
                .trim()
                .to_owned(),
        );
        let connect_url = job_connect_url(&server)?;
        let base = url::Url::parse(server.trim_end_matches('/'))
            .with_context(|| format!("SY_RUNNER_SERVER {server:?} is not a URL"))?;
        Ok(Self {
            connect_url,
            token,
            exec: CommandConfig::from_lookup(&get)?,
            claude: claude_config(&get, base)?,
        })
    }
}

/// Connects, retrying only failures to reach the server (a refusal is final).
async fn dial(cfg: &JobConfig) -> Result<conn::Ws> {
    let until = Instant::now() + CONNECT_FOR;
    loop {
        match conn::dial(&cfg.connect_url, &cfg.token, cfg.exec.max_output_bytes).await {
            Ok(ws) => return Ok(ws),
            Err(e) if conn::is_refusal(&e) || Instant::now() > until => {
                return Err(e).context("connecting to the server");
            }
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "runner job: the server is not reachable yet");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

/// Runs the one lease the server hands this job; `Ok` once its `finish` went out.
/// (The binary makes itself non-dumpable first; a test runs this inside its own process.)
pub async fn run(cfg: JobConfig, shutdown: impl std::future::Future<Output = ()>) -> Result<()> {
    let claude = ClaudeCode::new(cfg.claude.clone());
    let exec = Arc::new(LocalExecutor::new(cfg.exec.clone()).with_agents(Arc::new(claude)));
    let running = KillOnDrop(jobs::Running::default());
    let out = Arc::new(queue::Queue::default());
    let result = session(&cfg, &exec, &running.0, &out, shutdown).await;
    drop(running);
    exec.shutdown().await;
    result
}

/// However the job runner ends — even a dropped future — its job's process group goes with it.
struct KillOnDrop(jobs::Running);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        for lease in jobs::ids(&self.0) {
            jobs::cancel(&self.0, lease);
        }
    }
}

async fn session(
    cfg: &JobConfig,
    exec: &Arc<LocalExecutor>,
    running: &jobs::Running,
    out: &Arc<queue::Queue>,
    shutdown: impl std::future::Future<Output = ()>,
) -> Result<()> {
    let (mut sink, mut stream) = dial(cfg).await?.split();
    let send = |frame: &RunnerFrame| serde_json::to_string(frame).map(|t| Message::Text(t.into()));
    sink.send(send(&RunnerFrame::Hello {
        protocol: PROTOCOL,
        runner_version: crate::version::VERSION.to_owned(),
        hostname: conn::hostname(),
        capacity: 1,
        leases: Default::default(),
    })?)
    .await?;
    let welcome = tokio::time::timeout(WELCOME_WITHIN, stream.next())
        .await
        .context("no welcome")?;
    let heartbeat = match conn::parse(welcome)? {
        Some(ServerFrame::Welcome { heartbeat_ms, .. }) => {
            Duration::from_millis(heartbeat_ms.max(100))
        }
        Some(ServerFrame::Error { code, message, .. }) => {
            bail!("the server refused this job: {code:?}: {message}")
        }
        _ => bail!("expected welcome"),
    };
    tracing::info!(url = %cfg.connect_url, "runner job: connected");
    tokio::pin!(shutdown);
    let mut tick = tokio::time::interval(heartbeat);
    let mut started = false;
    loop {
        tokio::select! {
            () = &mut shutdown => bail!("terminated before the job finished"),
            frame = out.pop() => {
                let finished = matches!(frame, RunnerFrame::Finish { .. });
                sink.send(Message::Text(serde_json::to_string(&frame)?.into())).await?;
                if finished {
                    let _ = sink.close().await;
                    return Ok(());
                }
            }
            _ = tick.tick() => {
                let leases = jobs::ids(running);
                sink.send(send(&RunnerFrame::Heartbeat { leases })?).await?;
            }
            incoming = stream.next() => {
                let Some(frame) = conn::parse(incoming)? else { continue };
                match frame {
                    ServerFrame::Lease { lease, run_id, name, setup, main, mask, max_duration_ms, max_output_bytes, .. } => {
                        if started {
                            tracing::warn!(%lease, "runner job: a second lease ignored");
                            continue;
                        }
                        started = true;
                        jobs::start(Arc::clone(exec), Arc::clone(running), Arc::clone(out), jobs::Lease {
                            lease,
                            run_id,
                            name,
                            setup,
                            main,
                            mask,
                            max_duration: Duration::from_millis(max_duration_ms),
                            max_output_bytes: max_output_bytes as usize,
                        });
                    }
                    ServerFrame::Cancel { lease } => {
                        jobs::cancel(running, lease);
                        bail!("the server cancelled the job");
                    }
                    ServerFrame::Input { lease, seq, text } => jobs::input(running, lease, seq, text),
                    ServerFrame::Error { code, message, lease } => {
                        tracing::warn!(?code, ?lease, %message, "runner job: the server refused a frame");
                    }
                    ServerFrame::Token { .. } | ServerFrame::Welcome { .. } => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(pairs: &[(&str, &str)]) -> Result<JobConfig> {
        let map: std::collections::BTreeMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        JobConfig::from_lookup(|k| map.get(k).cloned())
    }

    #[test]
    fn a_job_needs_its_token_and_may_use_an_in_cluster_server() {
        let cfg = parse(&[
            ("SY_RUNNER_SERVER", "http://switchyard.switchyard.svc:8080"),
            ("SY_RUNNER_JOB_TOKEN", " sy_job_abc\n"),
            ("SY_RUNNER_WORKDIR", "/work"),
        ])
        .unwrap();
        assert_eq!(cfg.token, Secret::for_tests("sy_job_abc"));
        assert!(!format!("{cfg:?}").contains("sy_job_abc"));
        assert_eq!(
            cfg.connect_url.as_str(),
            "ws://switchyard.switchyard.svc:8080/runner/connect"
        );
        assert_eq!(cfg.exec.workdir, std::path::PathBuf::from("/work"));
        assert_eq!(
            cfg.claude.server.as_str(),
            "http://switchyard.switchyard.svc:8080/"
        );
        assert!(parse(&[("SY_RUNNER_SERVER", "https://sy.example.com")]).is_err());
        assert!(
            parse(&[
                ("SY_RUNNER_SERVER", "http://sy.example.com"),
                ("SY_RUNNER_JOB_TOKEN", "sy_job_abc"),
            ])
            .is_err()
        );
    }
}
