//! The runner daemon (`switchyard-runner daemon`, roadmap Fáze 6): dials out to the server over
//! a WebSocket (`tokio-tungstenite`), announces itself (`hello` with the leases it still runs),
//! sends a heartbeat every `heartbeat_ms`, runs each `lease` through [`LocalExecutor`]
//! ([`jobs`]), stops one on `cancel`, and renews its token past half its lifetime
//! (`token_refresh` → `token`, written atomically → `token_ack`). It reconnects with an
//! exponential backoff (1–60 s, jittered). A library function, so a test runs it as a task.
//!
//! Its frames go through one queue that outlives a connection: a `finish` produced while the
//! server is unreachable is delivered after the next `hello`. On shutdown it stops taking
//! leases and kills every process group; the server ends the leases when they expire.
//!
//! The daemon's code — and every command it runs — has the rights of the OS user it runs as
//! (Rozhodnutí 6/O4): run it as a dedicated user that owns nothing else, the token file `0600`.

pub mod config;
pub mod jobs;
pub mod token_file;

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures::{SinkExt, StreamExt};
use rand::Rng;
use tokio::sync::{Mutex, mpsc};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::exec::{CommandExecutor, LocalExecutor};

use super::protocol::{ErrorCode, PROTOCOL, RunnerFrame, ServerFrame, max_message_bytes};

pub use config::DaemonConfig;

const MIN_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(60);
const WELCOME_WITHIN: Duration = Duration::from_secs(10);

struct Daemon {
    cfg: DaemonConfig,
    exec: Arc<LocalExecutor>,
    running: jobs::Running,
    out_tx: mpsc::UnboundedSender<RunnerFrame>,
    out_rx: Mutex<mpsc::UnboundedReceiver<RunnerFrame>>,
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
    let exec = Arc::new(LocalExecutor::new(cfg.exec.clone()));
    exec.clean_workdir()
        .with_context(|| format!("cleaning {}", cfg.exec.workdir.display()))?;
    let (out_tx, out_rx) = mpsc::unbounded_channel();
    let d = Daemon {
        cfg,
        exec,
        running: jobs::Running::default(),
        out_tx,
        out_rx: Mutex::new(out_rx),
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
    d.exec.shutdown().await;
    result
}

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|h| h.trim().to_owned())
        .unwrap_or_else(|_| "unknown".to_owned())
}

async fn session(d: &Daemon, backoff: &mut Duration) -> End {
    match connected(d, backoff).await {
        Ok(end) => end,
        Err(e) => End::Retry(e),
    }
}

async fn connected(d: &Daemon, backoff: &mut Duration) -> Result<End> {
    let token = token_file::read(&d.cfg.token_file)?;
    let mut request = d.cfg.connect_url.as_str().into_client_request()?;
    request.headers_mut().insert(
        http::header::AUTHORIZATION,
        format!("Bearer {token}")
            .parse()
            .context("the token is not a header value")?,
    );
    let max = max_message_bytes(d.cfg.exec.max_output_bytes as u64) as usize;
    let ws_cfg = WebSocketConfig::default()
        .max_message_size(Some(max))
        .max_frame_size(Some(max));
    let (ws, _) = tokio_tungstenite::connect_async_with_config(request, Some(ws_cfg), false)
        .await
        .context("connecting to the server")?;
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
    let mut out = d.out_rx.lock().await;
    let mut tick = tokio::time::interval(heartbeat);
    let mut refreshing = false;
    loop {
        tokio::select! {
            frame = out.recv() => {
                let Some(frame) = frame else { bail!("the frame queue closed") };
                sink.send(send(&frame)?).await?;
            }
            _ = tick.tick() => {
                let leases = jobs::ids(&d.running);
                sink.send(send(&RunnerFrame::Heartbeat { leases })?).await?;
                let half_gone = expires.is_some_and(|e| e - chrono::Utc::now() < ttl / 2);
                if half_gone && !refreshing {
                    refreshing = true;
                    sink.send(send(&RunnerFrame::TokenRefresh {})?).await?;
                }
            }
            incoming = stream.next() => {
                let Some(frame) = parse(incoming)? else { continue };
                match frame {
                    ServerFrame::Lease { lease, run_id, command, argv, env, mask, max_duration_ms, max_output_bytes } => {
                        jobs::start(Arc::clone(&d.exec), Arc::clone(&d.running), d.out_tx.clone(), jobs::Lease {
                            lease,
                            run_id,
                            command,
                            argv,
                            env,
                            mask,
                            max_duration: Duration::from_millis(max_duration_ms),
                            max_output_bytes: max_output_bytes as usize,
                        });
                    }
                    ServerFrame::Cancel { lease } => {
                        jobs::cancel(&d.running, lease);
                    }
                    ServerFrame::Token { token, expires_at } => {
                        token_file::write(&d.cfg.token_file, &token)?;
                        expires = expires_at;
                        refreshing = false;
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

/// A frame off the socket: `None` for one to skip (ping, pong), an error when it closed.
fn parse(
    msg: Option<Result<Message, tokio_tungstenite::tungstenite::Error>>,
) -> Result<Option<ServerFrame>> {
    match msg {
        None => bail!("the server closed the connection"),
        Some(Err(e)) => Err(e.into()),
        Some(Ok(Message::Text(text))) => Ok(Some(
            serde_json::from_str(&text).context("a frame the runner does not understand")?,
        )),
        Some(Ok(Message::Close(_))) => bail!("the server closed the connection"),
        Some(Ok(_)) => Ok(None),
    }
}
