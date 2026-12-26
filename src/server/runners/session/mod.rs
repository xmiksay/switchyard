//! One runner's WebSocket session (roadmap Fáze 6): `hello` within 10 s (the current protocol only), one
//! live connection per runner (a second one is refused `already_connected`), `welcome`, then
//! frames both ways until either side closes or the runner is silent for a lease TTL. Every frame
//! about a lease is authorized against (this runner, that lease) by the hub (R6/T12): anything else
//! is answered `unknown_lease` and dropped; three such refusals within a minute close the
//! connection. A frame about a lease the server itself ended lately (a cancel, a lost lease) is
//! dropped quietly: the runner queued it before it saw the end. Leases outlive the connection —
//! they are the runner's, not the socket's. A heartbeat marks the runner seen, at most every
//! [`SEEN_EVERY`] heartbeats.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use futures::{SinkExt, StreamExt};
use serde_json::json;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::exec::Stream;
use crate::model::Runner;
use crate::runner::hub::{ConnInfo, ConnMsg, LeaseMsg, Route};
use crate::runner::protocol::{ErrorCode, PROTOCOL, RunnerFrame, ServerFrame};
use crate::server::state::AppState;

const HELLO_WITHIN: Duration = Duration::from_secs(10);
const MAX_REFUSALS: usize = 3;
const REFUSAL_WINDOW: Duration = Duration::from_secs(60);
/// `last_seen_at` is written every this many heartbeats (once a minute by default), not on each.
const SEEN_EVERY: u32 = 6;

type Sink = futures::stream::SplitSink<WebSocket, Message>;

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

pub async fn run(state: AppState, runner: Runner, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let first = tokio::time::timeout(HELLO_WITHIN, stream.next()).await;
    let Ok(Some(Ok(Message::Text(text)))) = first else {
        return;
    };
    let hello = match serde_json::from_str::<RunnerFrame>(&text) {
        Ok(RunnerFrame::Hello {
            protocol,
            runner_version,
            hostname,
            capacity,
            leases,
        }) => (protocol, runner_version, hostname, capacity, leases),
        _ => return close(&mut sink, ErrorCode::BadFrame, 1002, "expected hello").await,
    };
    let (protocol, runner_version, hostname, capacity, leases) = hello;
    if protocol != PROTOCOL {
        let message = format!("protocol {protocol} is not supported; supported: [{PROTOCOL}]");
        return close(&mut sink, ErrorCode::ProtocolUnsupported, 1002, &message).await;
    }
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
    let cfg = &state.cfg.runners;
    let welcome = ServerFrame::Welcome {
        runner_id: runner.id,
        name: runner.name.clone(),
        scope: runner.scope.kind().as_db().to_owned(),
        labels: runner.labels.clone(),
        heartbeat_ms: cfg.heartbeat.as_millis() as u64,
        lease_ttl_ms: cfg.lease_ttl.as_millis() as u64,
        max_message_bytes: crate::runner::protocol::max_message_bytes(
            state.cfg.commands.max_output_bytes as u64,
        ),
        token_expires_at: runner.token_expires_at,
        token_ttl_ms: cfg.token_ttl.as_millis() as u64,
    };
    if send(&mut sink, &welcome).await {
        // Leases it still runs that this server does not know (a restart, R6/O2): stop them.
        heartbeat(&state, &runner, &leases, &mut sink).await;
        serve(&state, &runner, &mut sink, &mut stream, &mut rx).await;
    }
    state.hub.disconnect(runner.id, conn_id);
}

/// Renews the leases this runner holds and cancels the ones it reports but does not hold.
async fn heartbeat(state: &AppState, runner: &Runner, leases: &BTreeSet<Uuid>, sink: &mut Sink) {
    let (held, unknown) = state.hub.held(runner.id, leases);
    let expires = chrono::Utc::now()
        + chrono::Duration::from_std(state.cfg.runners.lease_ttl)
            .unwrap_or_else(|_| chrono::Duration::zero());
    if let Err(e) = state
        .stores()
        .run()
        .extend_leases(runner.id, &held, expires)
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
    runner: &Runner,
    sink: &mut Sink,
    stream: &mut futures::stream::SplitStream<WebSocket>,
    rx: &mut mpsc::UnboundedReceiver<ConnMsg>,
) {
    let silence = state.cfg.runners.lease_ttl;
    let mut tally = Tally {
        refusals: Vec::new(),
        // `hello` just marked it seen.
        seen_at: Instant::now(),
    };
    loop {
        tokio::select! {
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
            incoming = tokio::time::timeout(silence, stream.next()) => {
                let text = match incoming {
                    Ok(Some(Ok(Message::Text(text)))) => text,
                    Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
                    Ok(Some(Ok(Message::Binary(_)))) => {
                        return close(sink, ErrorCode::BadFrame, 1003, "text frames only").await;
                    }
                    // Closed, broken, or silent past a lease TTL.
                    _ => return,
                };
                let frame = match serde_json::from_str::<RunnerFrame>(&text) {
                    Ok(f) => f,
                    Err(_) => return close(sink, ErrorCode::BadFrame, 1002, "bad frame").await,
                };
                if !handle(state, runner, frame, sink, &mut tally).await {
                    return;
                }
            }
        }
    }
}

/// What a session counts across frames.
struct Tally {
    refusals: Vec<Instant>,
    /// When `last_seen_at` was last written.
    seen_at: Instant,
}

/// One frame; `false` ends the session.
async fn handle(
    state: &AppState,
    runner: &Runner,
    frame: RunnerFrame,
    sink: &mut Sink,
    tally: &mut Tally,
) -> bool {
    let kind = frame.kind();
    let (lease, msg) = match frame {
        RunnerFrame::Hello { .. } => {
            close(sink, ErrorCode::BadFrame, 1002, "hello twice").await;
            return false;
        }
        RunnerFrame::Heartbeat { leases } => {
            heartbeat(state, runner, &leases, sink).await;
            if tally.seen_at.elapsed() >= state.cfg.runners.heartbeat * SEEN_EVERY {
                tally.seen_at = Instant::now();
                if let Err(e) = state.stores().runner().seen(runner.id).await {
                    tracing::error!(error = %e, "runner: recording last seen failed");
                }
            }
            return true;
        }
        RunnerFrame::TokenRefresh {} => {
            let runners = state.stores().runner();
            return match runners.renew(runner.id, state.cfg.runners.token_ttl).await {
                Ok((token, expires_at)) => {
                    send(
                        sink,
                        &ServerFrame::Token {
                            token,
                            expires_at: Some(expires_at),
                        },
                    )
                    .await
                }
                Err(e) => {
                    tracing::error!(error = %e, "runner: renewing the token failed");
                    true
                }
            };
        }
        RunnerFrame::TokenAck {} => {
            if let Err(e) = state.stores().runner().promote(runner.id).await {
                tracing::error!(error = %e, "runner: promoting the renewed token failed");
            }
            return true;
        }
        RunnerFrame::Started { lease } => (lease, LeaseMsg::Started),
        // The `input` stream is the server's own record of the messages it sent (Fáze 8).
        RunnerFrame::Event {
            lease,
            stream: Stream::Input,
            ..
        } => {
            let refused = ServerFrame::Error {
                code: ErrorCode::BadFrame,
                lease: Some(lease),
                message: "the input stream is written by the server only".into(),
            };
            return send(sink, &refused).await;
        }
        // Uncut: the server masks it once more and only then cuts it (`command_output`).
        RunnerFrame::Event {
            lease,
            stream,
            line,
            ..
        } => (lease, LeaseMsg::Event { stream, line }),
        RunnerFrame::Finish { lease, result } => (lease, LeaseMsg::Finish(result)),
        RunnerFrame::Turn { lease, report } => (lease, LeaseMsg::Turn(report)),
    };
    match state.hub.route(runner.id, lease, msg) {
        // Not the runner's fault, and possibly many (a chatty command): not a refusal.
        Route::Delivered | Route::Ended => true,
        Route::Unknown { foreign } => {
            if foreign {
                tracing::warn!(runner_id = %runner.id, %lease, frame = kind, "a runner sent a frame for another runner's lease");
            }
            let refused = ServerFrame::Error {
                code: ErrorCode::UnknownLease,
                lease: Some(lease),
                message: "no such lease on this runner".into(),
            };
            let now = Instant::now();
            let refusals = &mut tally.refusals;
            refusals.retain(|t| now.duration_since(*t) < REFUSAL_WINDOW);
            refusals.push(now);
            if !send(sink, &refused).await {
                return false;
            }
            if refusals.len() >= MAX_REFUSALS {
                close(
                    sink,
                    ErrorCode::UnknownLease,
                    1008,
                    "too many refused frames",
                )
                .await;
                return false;
            }
            true
        }
    }
}
