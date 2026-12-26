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

pub mod config;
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
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::exec::{JobExecutor, LocalExecutor};

use super::protocol::{
    ErrorCode, JobResult, PROTOCOL, RunnerFrame, ServerFrame, max_message_bytes,
};

pub use config::DaemonConfig;

const MIN_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(60);
const WELCOME_WITHIN: Duration = Duration::from_secs(10);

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
    let mut out = d.out.lock().await;
    if let Some(frame) = out.pending.take() {
        send_or_keep(&mut sink, &mut out.pending, frame).await?;
    }
    let mut tick = tokio::time::interval(heartbeat);
    let mut refreshing = false;
    loop {
        tokio::select! {
            frame = d.queue.pop() => {
                send_or_keep(&mut sink, &mut out.pending, frame).await?;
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

/// Sends a frame taken off the queue; if the socket broke, keeps it in `pending` for the next
/// connection (a lost `finish` would end its run `interrupted` instead of with its result).
async fn send_or_keep<S>(
    sink: &mut S,
    pending: &mut Option<RunnerFrame>,
    frame: RunnerFrame,
) -> Result<()>
where
    S: futures::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    let text = serde_json::to_string(&frame)?;
    if let Err(e) = sink.send(Message::Text(text.into())).await {
        *pending = Some(frame);
        return Err(e.into());
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::task::{Context as TaskContext, Poll};

    use tokio_tungstenite::tungstenite::Error as WsError;

    use super::*;

    /// A socket that just broke.
    struct Broken;

    impl futures::Sink<Message> for Broken {
        type Error = WsError;
        fn poll_ready(self: Pin<&mut Self>, _: &mut TaskContext<'_>) -> Poll<Result<(), WsError>> {
            Poll::Ready(Err(WsError::ConnectionClosed))
        }
        fn start_send(self: Pin<&mut Self>, _: Message) -> Result<(), WsError> {
            Err(WsError::ConnectionClosed)
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut TaskContext<'_>) -> Poll<Result<(), WsError>> {
            Poll::Ready(Ok(()))
        }
        fn poll_close(self: Pin<&mut Self>, _: &mut TaskContext<'_>) -> Poll<Result<(), WsError>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn a_frame_whose_send_broke_is_kept_for_the_next_connection() {
        let lease = uuid::Uuid::new_v4();
        let frame = RunnerFrame::Started { lease };
        let mut pending = None;
        assert!(
            send_or_keep(&mut Broken, &mut pending, frame)
                .await
                .is_err()
        );
        assert!(matches!(pending, Some(RunnerFrame::Started { lease: l }) if l == lease));

        let (mut ok, _rx) = futures::channel::mpsc::unbounded::<Message>();
        let mut pending = None;
        let frame = RunnerFrame::Started { lease };
        let mut sink = (&mut ok).sink_map_err(|_| WsError::ConnectionClosed);
        assert!(send_or_keep(&mut sink, &mut pending, frame).await.is_ok());
        assert!(pending.is_none());
    }
}
