//! One runner's WebSocket session (roadmap Fáze 6): `hello` within 10 s (the current protocol only), one
//! live connection per runner (a second one is refused `already_connected`), `welcome`, then
//! frames both ways until either side closes or the runner is silent for a lease TTL. Every frame
//! about a lease is authorized against (this runner, that lease) by the hub (R6/T12): anything else
//! is answered `unknown_lease` and dropped; three such refusals within a minute close the
//! connection. A frame about a lease the server itself ended lately (a cancel, a lost lease) is
//! dropped quietly: the runner queued it before it saw the end. Leases outlive the connection —
//! they are the runner's, not the socket's. A heartbeat marks the runner seen, at most every
//! [`SEEN_EVERY`] heartbeats.
//!
//! A k8s job's session ([`run_job`], Fáze 9) is the pool's, for one lease: its token is spent by
//! this `hello` (a second `hello` with it is `already_connected`), it never registers with the hub
//! as a connection — what the launcher forwards reaches it instead — and it gets the lease right
//! after `welcome`. Its end tells the launcher (the claim's `alive` goes).

mod frames;

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use futures::{SinkExt, StreamExt};
use serde_json::json;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::model::Runner;
use crate::runner::hub::{ConnInfo, ConnMsg};
use crate::runner::protocol::{ErrorCode, PROTOCOL, RunnerFrame, ServerFrame};
use crate::server::state::AppState;

use frames::{Tally, handle};

const HELLO_WITHIN: Duration = Duration::from_secs(10);
const MAX_REFUSALS: usize = 3;
const REFUSAL_WINDOW: Duration = Duration::from_secs(60);
/// `last_seen_at` is written every this many heartbeats (once a minute by default), not on each.
const SEEN_EVERY: u32 = 6;

type Sink = futures::stream::SplitSink<WebSocket, Message>;
type Stream = futures::stream::SplitStream<WebSocket>;

/// Who the session is: a runner, and for a k8s job the one lease it may speak of.
pub struct Peer {
    pub runner: Runner,
    pub only: Option<Uuid>,
}

async fn send(sink: &mut Sink, frame: &ServerFrame) -> bool {
    match serde_json::to_string(frame) {
        Ok(text) => sink.send(Message::Text(text.into())).await.is_ok(),
        Err(_) => false,
    }
}

async fn close(sink: &mut Sink, code: ErrorCode, close_code: u16, message: &str) {
    let _ = send(
        sink,
        &ServerFrame::Error {
            code,
            lease: None,
            message: message.to_owned(),
        },
    )
    .await;
    let _ = sink
        .send(Message::Close(Some(CloseFrame {
            code: close_code,
            reason: "".into(),
        })))
        .await;
}

/// What a `hello` came to.
enum Hello {
    /// At the current protocol: its runner version, hostname, capacity and the leases it still
    /// runs.
    Accepted(String, String, u32, BTreeSet<Uuid>),
    /// At another protocol: not answered yet — the caller records it first, then
    /// [`refuse_protocol`], so the runner's refusal is never ahead of its record.
    Refused(u32),
    /// No `hello` in time, or not one (closed).
    Gone,
}

/// Answers a `hello` at another protocol `protocol_unsupported` and closes.
async fn refuse_protocol(sink: &mut Sink, protocol: u32) {
    let message = format!("protocol {protocol} is not supported; supported: [{PROTOCOL}]");
    close(sink, ErrorCode::ProtocolUnsupported, 1002, &message).await;
}

/// `hello` within [`HELLO_WITHIN`] at the current protocol; anything else but another protocol
/// ([`Hello::Refused`], answered by the caller) is answered and closed.
async fn hello(sink: &mut Sink, stream: &mut Stream) -> Hello {
    let first = tokio::time::timeout(HELLO_WITHIN, stream.next()).await;
    let Ok(Some(Ok(Message::Text(text)))) = first else {
        return Hello::Gone;
    };
    let Ok(RunnerFrame::Hello {
        protocol,
        runner_version,
        hostname,
        capacity,
        leases,
    }) = serde_json::from_str::<RunnerFrame>(&text)
    else {
        close(sink, ErrorCode::BadFrame, 1002, "expected hello").await;
        return Hello::Gone;
    };
    if protocol != PROTOCOL {
        return Hello::Refused(protocol);
    }
    Hello::Accepted(runner_version, hostname, capacity, leases)
}

fn welcome(state: &AppState, runner: &Runner, name: String, job: bool) -> ServerFrame {
    let cfg = &state.cfg.runners;
    ServerFrame::Welcome {
        runner_id: runner.id,
        name,
        scope: runner.scope.kind().as_db().to_owned(),
        labels: runner.labels.clone(),
        heartbeat_ms: cfg.heartbeat.as_millis() as u64,
        lease_ttl_ms: cfg.lease_ttl.as_millis() as u64,
        max_message_bytes: crate::runner::protocol::max_message_bytes(
            state.cfg.commands.max_output_bytes as u64,
        ),
        // A job's token is spent: nothing to renew.
        token_expires_at: if job { None } else { runner.token_expires_at },
        token_ttl_ms: if job {
            0
        } else {
            cfg.token_ttl.as_millis() as u64
        },
    }
}

pub async fn run(state: AppState, runner: Runner, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let (runner_version, hostname, capacity, leases) = match hello(&mut sink, &mut stream).await {
        Hello::Accepted(version, hostname, capacity, leases) => {
            (version, hostname, capacity, leases)
        }
        // The token was checked before the upgrade: a known runner, so the Errors section can
        // say why it is not connected (#88). Not while the runner is connected: an old daemon
        // still holding the token of its upgraded successor says nothing about the runner, and
        // its record would outlive the good connection.
        // Recorded before it is answered: refusals of one runner in a row land in order.
        Hello::Refused(protocol) => {
            if !state.hub.status(runner.id).0
                && let Err(e) = state
                    .stores()
                    .runner()
                    .refused_hello(runner.id, protocol)
                    .await
            {
                tracing::error!(error = %e, "runner: recording a refused hello failed");
            }
            return refuse_protocol(&mut sink, protocol).await;
        }
        Hello::Gone => return,
    };
    let capacity = capacity.clamp(1, 64) as usize;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let info = ConnInfo {
        name: runner.name.clone(),
        scope: runner.scope,
        labels: runner.labels.clone(),
        capacity,
        k8s: false,
    };
    let Some(conn_id) = state.hub.connect(runner.id, info, tx) else {
        tracing::warn!(runner_id = %runner.id, "a second connection of a connected runner refused");
        return close(
            &mut sink,
            ErrorCode::AlreadyConnected,
            1008,
            "already connected",
        )
        .await;
    };
    let hello_json =
        json!({"runner_version": runner_version, "hostname": hostname, "capacity": capacity});
    if let Err(e) = state.stores().runner().hello(runner.id, hello_json).await {
        tracing::error!(error = %e, "runner: recording hello failed");
    }
    let welcome = welcome(&state, &runner, runner.name.clone(), false);
    if send(&mut sink, &welcome).await {
        // Leases it still runs that this server does not know (a restart, R6/O2): stop them.
        heartbeat(&state, runner.id, &leases, &mut sink).await;
        let peer = Peer { runner, only: None };
        serve(&state, &peer, &mut sink, &mut stream, &mut rx).await;
        state.hub.disconnect(peer.runner.id, conn_id);
    } else {
        state.hub.disconnect(runner.id, conn_id);
    }
}

/// A k8s job's session (Fáze 9): `pool` is the pool's runner row, `token` the job token the
/// connect checked; its `hello` spends it.
pub async fn run_job(state: AppState, pool: Runner, token: String, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    // A job's pod runs the server's own image: a refused protocol is not the pool row's to
    // record.
    match hello(&mut sink, &mut stream).await {
        Hello::Accepted(..) => {}
        Hello::Refused(protocol) => return refuse_protocol(&mut sink, protocol).await,
        Hello::Gone => return,
    }
    let claim = state.k8s.as_ref().and_then(|k| k.tokens.claim(&token));
    drop(token);
    let Some(mut claim) = claim else {
        return close(
            &mut sink,
            ErrorCode::AlreadyConnected,
            1008,
            "already connected",
        )
        .await;
    };
    let name = crate::k8s::spec::job_name(claim.lease);
    let welcome = welcome(&state, &pool, name, true);
    if send(&mut sink, &welcome).await && send(&mut sink, &claim.frame).await {
        let peer = Peer {
            runner: pool,
            only: Some(claim.lease),
        };
        serve(&state, &peer, &mut sink, &mut stream, &mut claim.rx).await;
    }
    // `claim.alive` goes here: the launcher learns the pod's session is over.
}

/// Renews the leases this runner holds and cancels the ones it reports but does not hold.
async fn heartbeat(state: &AppState, runner_id: Uuid, leases: &BTreeSet<Uuid>, sink: &mut Sink) {
    let (held, unknown) = state.hub.held(runner_id, leases);
    let expires = chrono::Utc::now()
        + chrono::Duration::from_std(state.cfg.runners.lease_ttl)
            .unwrap_or_else(|_| chrono::Duration::zero());
    if let Err(e) = state
        .stores()
        .run()
        .extend_leases(runner_id, &held, expires)
        .await
    {
        tracing::error!(error = %e, "runner: renewing leases failed");
    }
    for lease in unknown {
        let _ = send(sink, &ServerFrame::Cancel { lease }).await;
    }
}

async fn serve(
    state: &AppState,
    peer: &Peer,
    sink: &mut Sink,
    stream: &mut Stream,
    rx: &mut mpsc::UnboundedReceiver<ConnMsg>,
) {
    let silence = state.cfg.runners.lease_ttl;
    let mut tally = Tally {
        refusals: Vec::new(),
        // `hello` just marked it seen.
        seen_at: Instant::now(),
    };
    // Silence is measured from the last frame heard, not from the last loop turn: frames the
    // server sends must not keep a half-open connection alive.
    let mut heard = tokio::time::Instant::now();
    loop {
        // Biased, the silence check last: after `handle` was held up (a slow database), frames
        // the runner sent meanwhile wait in the socket, and closing on them unread would lose
        // a `finish` the runner already counts as sent.
        tokio::select! {
            biased;
            out = rx.recv() => match out {
                Some(ConnMsg::Frame(frame)) => {
                    if !send(sink, &frame).await {
                        return;
                    }
                }
                Some(ConnMsg::Close(code, message)) => {
                    return close(sink, code, 1008, &message).await;
                }
                None => return,
            },
            incoming = stream.next() => {
                heard = tokio::time::Instant::now();
                let text = match incoming {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    Some(Ok(Message::Binary(_))) => {
                        return close(sink, ErrorCode::BadFrame, 1003, "text frames only").await;
                    }
                    // Closed or broken.
                    _ => return,
                };
                let frame = match serde_json::from_str::<RunnerFrame>(&text) {
                    Ok(f) => f,
                    Err(_) => return close(sink, ErrorCode::BadFrame, 1002, "bad frame").await,
                };
                if !handle(state, peer, frame, sink, &mut tally).await {
                    return;
                }
            }
            // Silent past a lease TTL.
            () = tokio::time::sleep_until(heard + silence) => return,
        }
    }
}
