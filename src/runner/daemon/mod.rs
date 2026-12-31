//! The runner daemon (`switchyard-runner daemon`, roadmap Fáze 6): dials out to the server over
//! a WebSocket (`tokio-tungstenite`), announces itself (`hello` with the leases it still runs),
//! sends a heartbeat every `heartbeat_ms`, runs each `lease` through [`LocalExecutor`]
//! ([`jobs`]), stops one on `cancel`, and renews its token past half its lifetime
//! (`token_refresh` → `token`, written atomically → `token_ack`). It reconnects with an
//! exponential backoff (1–60 s, jittered). A library function, so a test runs it as a task.
//!
//! Its frames go through one queue that outlives a connection ([`queue`], live `event` frames
//! capped): a `finish` produced while the server is unreachable is delivered after the next
//! `hello`, and a frame whose send broke with the socket is put back ([`Outbox::pending`]) and
//! sent first on the next connection. On shutdown it stops taking leases and kills every process
//! group; the server ends the leases when they expire.
//!
//! The daemon's code — and every command it runs — has the rights of the OS user it runs as
//! (Rozhodnutí 6/O4): run it as a dedicated user that owns nothing else, the token file `0600`.

pub mod claude_check;
pub mod config;
pub mod conn;
pub mod job_mode;
pub mod jobs;
pub mod queue;
pub mod token_file;

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures::{SinkExt, StreamExt};
use rand::Rng;
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::Message;

use crate::exec::{JobExecutor, LocalExecutor};

use super::protocol::{ErrorCode, JobResult, PROTOCOL, RunnerFrame, ServerFrame};
use conn::{hostname, parse, send_or_keep};

pub use config::DaemonConfig;

const MIN_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(60);
const WELCOME_WITHIN: Duration = Duration::from_secs(10);
/// A token refresh the server did not answer (its renew failed) is asked for again after this.
const REFRESH_RETRY: Duration = Duration::from_secs(60);

struct Daemon {
    cfg: DaemonConfig,
    exec: Arc<LocalExecutor>,
    running: jobs::Running,
    queue: Arc<queue::Queue>,
    out: Mutex<Outbox>,
}

/// The live connection's hold on the frame queue (one connection takes frames at a time).
struct Outbox {
    /// A frame taken off the queue whose send failed: it goes out before anything else.
    pending: Option<RunnerFrame>,
}

impl Drop for Daemon {
    /// However the daemon ends — even a dropped future — no job outlives it: an aborted job's
    /// dropped future kills its process group.
    fn drop(&mut self) {
        for lease in jobs::ids(&self.running) {
            jobs::cancel(&self.running, lease);
        }
    }
}

/// Why a session ended.
enum End {
    /// Try again after the backoff.
    Retry(anyhow::Error),
    /// The server ended this runner's trust: stop.
    Fatal(String),
}

/// Runs until `shutdown` resolves (or the server revokes the runner).
pub async fn run(cfg: DaemonConfig, shutdown: impl std::future::Future<Output = ()>) -> Result<()> {
    if nix::unistd::geteuid().is_root() {
        tracing::warn!(
            "switchyard-runner runs as root: every command it runs has root's rights — run it \
             as a dedicated user"
        );
    }
    token_file::read(&cfg.token_file)?;
    for warning in claude_check::warnings(&cfg.claude, cfg.home.as_deref()) {
        tracing::warn!("runner: {warning}");
    }
    let claude = crate::agent::runtime::ClaudeCode::new(cfg.claude.clone());
    let exec = Arc::new(LocalExecutor::new(cfg.exec.clone()).with_agents(Arc::new(claude)));
    exec.clean_workdir()
        .with_context(|| format!("cleaning {}", cfg.exec.workdir.display()))?;
    let sweeper = tokio::spawn(sweep_sessions(
        cfg.exec.workdir.clone(),
        cfg.claude.config_dir.clone(),
    ));
    let d = Daemon {
        cfg,
        exec,
        running: jobs::Running::default(),
        queue: Arc::new(queue::Queue::default()),
        out: Mutex::new(Outbox { pending: None }),
    };
    tokio::pin!(shutdown);
    let mut backoff = MIN_BACKOFF;
    let result = loop {
        let end = tokio::select! {
            () = &mut shutdown => break Ok(()),
            end = session(&d, &mut backoff) => end,
        };
        match end {
            End::Fatal(why) => break Err(anyhow::anyhow!("the server ended this runner: {why}")),
            End::Retry(e) => tracing::warn!(error = %format!("{e:#}"), "runner: disconnected"),
        }
        let jitter = rand::rng().random_range(0..=backoff.as_millis() as u64 / 4);
        let wait = backoff + Duration::from_millis(jitter);
        backoff = (backoff * 2).min(MAX_BACKOFF);
        tokio::select! {
            () = &mut shutdown => break Ok(()),
            () = tokio::time::sleep(wait) => {}
        }
    };
    sweeper.abort();
    d.exec.shutdown().await;
    result
}

/// Removes expired session workspaces at start and every `SWEEP_EVERY` (Fáze 8).
async fn sweep_sessions(workdir: std::path::PathBuf, config_dir: Option<std::path::PathBuf>) {
    let mut tick = tokio::time::interval(crate::exec::local_session::SWEEP_EVERY);
    loop {
        tick.tick().await;
        let (w, c) = (workdir.clone(), config_dir.clone());
        let swept = tokio::task::spawn_blocking(move || {
            crate::exec::local_session::sweep(&w, c.as_deref(), std::time::SystemTime::now())
        })
        .await;
        match swept {
            Ok(Ok(0)) => {}
            Ok(Ok(n)) => tracing::info!(sessions = n, "runner: expired session workspaces removed"),
            Ok(Err(e)) => tracing::warn!(error = %e, "runner: sweeping session workspaces failed"),
            Err(e) => tracing::warn!(error = %e, "runner: the session sweep panicked"),
        }
    }
}

async fn session(d: &Daemon, backoff: &mut Duration) -> End {
    match connected(d, backoff).await {
        Ok(end) => end,
        Err(e) => End::Retry(e),
    }
}

async fn connected(d: &Daemon, backoff: &mut Duration) -> Result<End> {
    let token = token_file::read(&d.cfg.token_file)?;
    let ws = conn::dial(&d.cfg.connect_url, &token, d.cfg.exec.max_output_bytes).await?;
    let (mut sink, mut stream) = ws.split();
    let send = |frame: &RunnerFrame| serde_json::to_string(frame).map(|t| Message::Text(t.into()));
    sink.send(send(&RunnerFrame::Hello {
        protocol: PROTOCOL,
        runner_version: crate::version::VERSION.to_owned(),
        hostname: hostname(),
        capacity: d.cfg.exec.max_concurrent as u32,
        leases: jobs::ids(&d.running),
    })?)
    .await?;
    let welcome = tokio::time::timeout(WELCOME_WITHIN, stream.next())
        .await
        .context("no welcome")?;
    let (heartbeat, ttl, mut expires) = match parse(welcome)? {
        Some(ServerFrame::Welcome {
            heartbeat_ms,
            token_ttl_ms,
            token_expires_at,
            ..
        }) => (
            Duration::from_millis(heartbeat_ms.max(100)),
            chrono::Duration::milliseconds(token_ttl_ms as i64),
            token_expires_at,
        ),
        Some(ServerFrame::Error { code, message, .. }) => return Ok(refused(code, message)),
        _ => bail!("expected welcome"),
    };
    tracing::info!(url = %d.cfg.connect_url, "runner: connected");
    *backoff = MIN_BACKOFF;
    let mut out = d.out.lock().await;
    if let Some(frame) = out.pending.take() {
        send_or_keep(&mut sink, &mut out.pending, frame).await?;
    }
    let mut tick = tokio::time::interval(heartbeat);
    let mut refreshing: Option<tokio::time::Instant> = None;
    loop {
        tokio::select! {
            frame = d.queue.pop() => {
                send_or_keep(&mut sink, &mut out.pending, frame).await?;
            }
            _ = tick.tick() => {
                let leases = jobs::ids(&d.running);
                sink.send(send(&RunnerFrame::Heartbeat { leases })?).await?;
                let half_gone = expires.is_some_and(|e| e - chrono::Utc::now() < ttl / 2);
                if half_gone && refreshing.is_none_or(|at| at.elapsed() >= REFRESH_RETRY) {
                    refreshing = Some(tokio::time::Instant::now());
                    sink.send(send(&RunnerFrame::TokenRefresh {})?).await?;
                }
            }
            incoming = stream.next() => {
                let Some(frame) = parse(incoming)? else { continue };
                match frame {
                    ServerFrame::Lease { lease, image: Some(_), .. } => {
                        // Defence in depth: the hub never sends one here (Rozhodnutí 9).
                        d.queue.push(RunnerFrame::Finish { lease, result: JobResult::SpawnFailed {
                            message: "image jobs run on the k8s pool only".into(),
                        }});
                    }
                    ServerFrame::Lease { lease, run_id, name, setup, main, mask, max_duration_ms, max_output_bytes, image: None } => {
                        jobs::start(Arc::clone(&d.exec), Arc::clone(&d.running), Arc::clone(&d.queue), jobs::Lease {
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
                        jobs::cancel(&d.running, lease);
                    }
                    ServerFrame::Input { lease, seq, text } => {
                        jobs::input(&d.running, lease, seq, text);
                    }
                    ServerFrame::MemoryAck { lease, ack } => jobs::memory_ack(&d.running, lease, ack),
                    ServerFrame::Token { token, expires_at } => {
                        token_file::write(&d.cfg.token_file, &token)?;
                        expires = expires_at;
                        refreshing = None;
                        sink.send(send(&RunnerFrame::TokenAck {})?).await?;
                        tracing::info!("runner: token renewed");
                    }
                    ServerFrame::Error { code, message, lease } => match code {
                        ErrorCode::Revoked | ErrorCode::ProtocolUnsupported => {
                            return Ok(refused(code, message));
                        }
                        _ => tracing::warn!(?code, ?lease, %message, "runner: the server refused a frame"),
                    },
                    ServerFrame::Welcome { .. } => {}
                }
            }
        }
    }
}

fn refused(code: ErrorCode, message: String) -> End {
    match code {
        ErrorCode::Revoked | ErrorCode::ProtocolUnsupported => {
            End::Fatal(format!("{code:?}: {message}"))
        }
        _ => End::Retry(anyhow::anyhow!("{code:?}: {message}")),
    }
}
