//! The frames of a runner's session (split from `session.rs`, Fáze 9): every frame about a
//! lease is authorized by the hub against (this runner, that lease) (R6/T12); a k8s job's session
//! ([`Peer::only`]) is held to its one lease and cannot renew a token.

use std::collections::BTreeSet;
use std::time::Instant;

use uuid::Uuid;

use crate::exec::Stream;
use crate::runner::hub::{LeaseMsg, Route};
use crate::runner::protocol::{ErrorCode, RunnerFrame, ServerFrame};
use crate::server::state::AppState;

use super::{MAX_REFUSALS, Peer, REFUSAL_WINDOW, SEEN_EVERY, Sink, close, heartbeat, send};

/// What a session counts across frames.
pub(super) struct Tally {
    pub(super) refusals: Vec<Instant>,
    /// When `last_seen_at` was last written.
    pub(super) seen_at: Instant,
}

/// One frame; `false` ends the session.
pub(super) async fn handle(
    state: &AppState,
    peer: &Peer,
    frame: RunnerFrame,
    sink: &mut Sink,
    tally: &mut Tally,
) -> bool {
    let runner = &peer.runner;
    let kind = frame.kind();
    let (lease, msg) = match frame {
        RunnerFrame::Hello { .. } => {
            close(sink, ErrorCode::BadFrame, 1002, "hello twice").await;
            return false;
        }
        RunnerFrame::Heartbeat { leases } => {
            // A job renews its own lease only.
            let leases: BTreeSet<Uuid> = match peer.only {
                Some(only) => leases.into_iter().filter(|l| *l == only).collect(),
                None => leases,
            };
            heartbeat(state, runner.id, &leases, sink).await;
            if peer.only.is_none()
                && tally.seen_at.elapsed() >= state.cfg.runners.heartbeat * SEEN_EVERY
            {
                tally.seen_at = Instant::now();
                if let Err(e) = state.stores().runner().seen(runner.id).await {
                    tracing::error!(error = %e, "runner: recording last seen failed");
                }
            }
            return true;
        }
        RunnerFrame::TokenRefresh {} | RunnerFrame::TokenAck {} if peer.only.is_some() => {
            let refused = ServerFrame::Error {
                code: ErrorCode::BadFrame,
                lease: None,
                message: "a job's token is spent by its hello; it is never renewed".into(),
            };
            return send(sink, &refused).await;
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
        RunnerFrame::Setup { lease, report } => (lease, LeaseMsg::Setup(report)),
        RunnerFrame::Finish { lease, result } => (lease, LeaseMsg::Finish(result)),
        RunnerFrame::Turn { lease, report } => (lease, LeaseMsg::Turn(report)),
        RunnerFrame::Memory { lease, sync } => (lease, LeaseMsg::Memory(sync)),
    };
    // A job's session is about its one lease: anything else is refused like a foreign lease.
    let route = match peer.only {
        Some(only) if only != lease => Route::Unknown { foreign: true },
        _ => state.hub.route(runner.id, lease, msg),
    };
    match route {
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
            if !send(sink, &refused).await {
                return false;
            }
            // Only another runner's lease counts against the connection: frames a runner queued
            // for a lease this server forgot (a restart, a long outage) are stale, not hostile,
            // and closing on them would make it flap until its queue drained.
            if !foreign {
                return true;
            }
            let now = Instant::now();
            let refusals = &mut tally.refusals;
            refusals.retain(|t| now.duration_since(*t) < REFUSAL_WINDOW);
            refusals.push(now);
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
