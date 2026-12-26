//! The server's in-memory side of its runners (roadmap Fáze 6, R6/T3/T4): who is connected, the
//! jobs waiting for a runner (FIFO), and every lease handed out. A plain structure behind a
//! `std::sync::Mutex` — no `await` under the lock, no database. One replica (roadmap §1).
//!
//! A lease is bound to its **runner**, not to a connection: after a network drop the runner
//! takes it over with its next connection. A frame about a lease passes only when the lease is
//! this runner's (R6/T12); anything else is `unknown_lease`.
//!
//! A lease the server ended on purpose (a cancel, a lost heartbeat, a kick) is remembered for a
//! lease TTL: the runner may still send the frames it queued before it saw the end, and those
//! are [`Route::Ended`], not a misbehaving runner.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::exec::{Placement, RunnerRef, Stream};
use crate::model::Scope;

use super::placement::eligible;
use super::protocol::{ErrorCode, JobResult, ServerFrame};

/// What a connection's writer gets.
// A wire frame lives for one send; boxing its big variant would only add noise to every match.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum ConnMsg {
    Frame(ServerFrame),
    /// Send an `error` frame, then close.
    Close(ErrorCode, String),
}

/// What a lease's waiter (`exec::RunnerExecutor`) gets.
// A wire frame lives for one send; boxing its big variant would only add noise to every match.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum LeaseMsg {
    Started,
    Event {
        stream: Stream,
        line: String,
    },
    Finish(JobResult),
    /// The runner is gone (`runner_lost`, `runner_revoked`): nobody knows how the job ended.
    Lost(&'static str),
}

/// A job assigned to a runner.
#[derive(Debug)]
pub struct Assigned {
    pub runner: RunnerRef,
    pub msgs: mpsc::UnboundedReceiver<LeaseMsg>,
}

/// A connected runner, as `hello` and the registry describe it.
#[derive(Debug, Clone)]
pub struct ConnInfo {
    pub name: String,
    pub scope: Scope,
    pub labels: BTreeSet<String>,
    pub capacity: usize,
}

struct Conn {
    id: u64,
    info: ConnInfo,
    tx: mpsc::UnboundedSender<ConnMsg>,
}

struct Waiting {
    id: u64,
    placement: Placement,
    reply: oneshot::Sender<Assigned>,
}

struct LeaseEntry {
    runner_id: Uuid,
    to_waiter: mpsc::UnboundedSender<LeaseMsg>,
}

#[derive(Default)]
struct Inner {
    next: u64,
    conns: BTreeMap<Uuid, Conn>,
    queue: VecDeque<Waiting>,
    leases: BTreeMap<Uuid, LeaseEntry>,
    /// Leases this server ended while their runner may still run them: lease → (runner, when).
    ended: BTreeMap<Uuid, (Uuid, Instant)>,
}

impl Inner {
    fn remember_ended(&mut self, lease: Uuid, runner_id: Uuid, keep: Duration) {
        let now = Instant::now();
        self.ended
            .retain(|_, (_, at)| now.duration_since(*at) < keep);
        self.ended.insert(lease, (runner_id, now));
    }
}

/// How a frame about a lease was routed.
#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    Delivered,
    /// Not this runner's lease; `foreign` when another runner holds it.
    Unknown {
        foreign: bool,
    },
    /// This runner's lease that the server ended lately (frames it sent before it saw the end).
    Ended,
}

pub struct Hub {
    inner: Mutex<Inner>,
    /// How long an ended lease is remembered ([`Route::Ended`]): a lease TTL.
    ended_for: Duration,
}

impl Default for Hub {
    fn default() -> Self {
        Self::new(Duration::from_secs(30))
    }
}

impl Hub {
    pub fn new(ended_for: Duration) -> Self {
        Self {
            inner: Mutex::default(),
            ended_for,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // A poisoned lock only means a panic elsewhere; the maps are still consistent.
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Registers a live connection; `None` when the runner already has one.
    pub fn connect(
        &self,
        runner_id: Uuid,
        info: ConnInfo,
        tx: mpsc::UnboundedSender<ConnMsg>,
    ) -> Option<u64> {
        let mut inner = self.lock();
        if inner.conns.contains_key(&runner_id) {
            return None;
        }
        inner.next += 1;
        let id = inner.next;
        inner.conns.insert(runner_id, Conn { id, info, tx });
        dispatch(&mut inner);
        Some(id)
    }

    /// Forgets connection `conn_id` (its leases stay the runner's until they expire).
    pub fn disconnect(&self, runner_id: Uuid, conn_id: u64) {
        let mut inner = self.lock();
        if inner.conns.get(&runner_id).is_some_and(|c| c.id == conn_id) {
            inner.conns.remove(&runner_id);
        }
    }

    /// The runner was renamed or relabelled: its live connection dispatches by the new values at
    /// once (leases it already holds keep running).
    pub fn update(&self, runner_id: Uuid, name: &str, labels: &BTreeSet<String>) {
        let mut inner = self.lock();
        if let Some(conn) = inner.conns.get_mut(&runner_id) {
            conn.info.name = name.to_owned();
            conn.info.labels = labels.clone();
        }
        dispatch(&mut inner);
    }

    /// Ends the runner's trust: closes its connection with `code` and loses every lease it holds
    /// (`kind`, e.g. `runner_revoked`). Returns those leases.
    pub fn kick(&self, runner_id: Uuid, code: ErrorCode, kind: &'static str) -> Vec<Uuid> {
        let mut inner = self.lock();
        if let Some(conn) = inner.conns.remove(&runner_id) {
            let _ = conn.tx.send(ConnMsg::Close(code, kind.to_owned()));
        }
        let leases: Vec<Uuid> = inner
            .leases
            .iter()
            .filter(|(_, l)| l.runner_id == runner_id)
            .map(|(id, _)| *id)
            .collect();
        for id in &leases {
            if let Some(l) = inner.leases.remove(id) {
                let _ = l.to_waiter.send(LeaseMsg::Lost(kind));
                inner.remember_ended(*id, runner_id, self.ended_for);
            }
        }
        leases
    }

    /// Queues a job; the receiver gets its runner. Drop the id with [`Hub::dequeue`].
    pub fn enqueue(&self, placement: Placement) -> (u64, oneshot::Receiver<Assigned>) {
        let (reply, rx) = oneshot::channel();
        let mut inner = self.lock();
        inner.next += 1;
        let id = inner.next;
        inner.queue.push_back(Waiting {
            id,
            placement,
            reply,
        });
        dispatch(&mut inner);
        (id, rx)
    }

    pub fn dequeue(&self, id: u64) {
        self.lock().queue.retain(|w| w.id != id);
    }

    /// Sends `frame` to the runner's live connection; `false` when it has none.
    pub fn send(&self, runner_id: Uuid, frame: ServerFrame) -> bool {
        let inner = self.lock();
        inner
            .conns
            .get(&runner_id)
            .is_some_and(|c| c.tx.send(ConnMsg::Frame(frame)).is_ok())
    }

    /// The lease is over: forgotten, its slot free. With `cancel` its runner is told to stop.
    pub fn release(&self, lease: Uuid, cancel: bool) {
        let mut inner = self.lock();
        if let Some(l) = inner.leases.remove(&lease) {
            inner.remember_ended(lease, l.runner_id, self.ended_for);
            if cancel && let Some(conn) = inner.conns.get(&l.runner_id) {
                let _ = conn.tx.send(ConnMsg::Frame(ServerFrame::Cancel { lease }));
            }
        }
        dispatch(&mut inner);
    }

    /// The lease was lost (its heartbeat expired): its waiter learns `kind`, its slot is free.
    pub fn lost(&self, lease: Uuid, kind: &'static str) {
        let mut inner = self.lock();
        if let Some(l) = inner.leases.remove(&lease) {
            let _ = l.to_waiter.send(LeaseMsg::Lost(kind));
            inner.remember_ended(lease, l.runner_id, self.ended_for);
        }
        dispatch(&mut inner);
    }

    /// Hands a frame of `runner_id` about `lease` to its waiter. A `finish` ends the lease.
    pub fn route(&self, runner_id: Uuid, lease: Uuid, msg: LeaseMsg) -> Route {
        let mut inner = self.lock();
        match inner.leases.get(&lease) {
            None => {
                let ended = inner
                    .ended
                    .get(&lease)
                    .is_some_and(|(r, at)| *r == runner_id && at.elapsed() < self.ended_for);
                return if ended {
                    Route::Ended
                } else {
                    Route::Unknown { foreign: false }
                };
            }
            Some(l) if l.runner_id != runner_id => return Route::Unknown { foreign: true },
            Some(_) => {}
        }
        let finish = matches!(msg, LeaseMsg::Finish(_));
        if let Some(l) = inner.leases.get(&lease) {
            let _ = l.to_waiter.send(msg);
        }
        if finish {
            inner.leases.remove(&lease);
            dispatch(&mut inner);
        }
        Route::Delivered
    }

    /// Splits `leases` a runner reports into the ones it holds and the ones it does not.
    pub fn held(&self, runner_id: Uuid, leases: &BTreeSet<Uuid>) -> (Vec<Uuid>, Vec<Uuid>) {
        let inner = self.lock();
        leases.iter().partition(|id| {
            inner
                .leases
                .get(id)
                .is_some_and(|l| l.runner_id == runner_id)
        })
    }

    /// Jobs waiting for a runner (`/metrics`).
    pub fn queued(&self) -> usize {
        self.lock().queue.len()
    }

    /// Runners with a live connection.
    pub fn connected(&self) -> BTreeMap<Uuid, usize> {
        let inner = self.lock();
        inner
            .conns
            .keys()
            .map(|id| (*id, active(&inner, *id)))
            .collect()
    }

    /// Whether the runner is connected, and its active leases.
    pub fn status(&self, runner_id: Uuid) -> (bool, usize) {
        let inner = self.lock();
        (
            inner.conns.contains_key(&runner_id),
            active(&inner, runner_id),
        )
    }

    /// Server shutdown: every runner is told to stop every lease.
    pub fn cancel_all(&self) {
        let mut inner = self.lock();
        let leases = std::mem::take(&mut inner.leases);
        for (lease, l) in leases {
            if let Some(conn) = inner.conns.get(&l.runner_id) {
                let _ = conn.tx.send(ConnMsg::Frame(ServerFrame::Cancel { lease }));
            }
            let _ = l.to_waiter.send(LeaseMsg::Lost("interrupted"));
        }
    }
}

fn active(inner: &Inner, runner_id: Uuid) -> usize {
    inner
        .leases
        .values()
        .filter(|l| l.runner_id == runner_id)
        .count()
}

/// Assigns waiting jobs, oldest first, each to the least busy eligible runner with a free slot
/// (ties by name, so it is deterministic).
fn dispatch(inner: &mut Inner) {
    // A waiter that gave up (queue_ttl, cancel) right after its job was assigned never took the
    // `Assigned` out of the oneshot: no lease frame went out, so its slot is simply freed.
    inner.leases.retain(|_, l| !l.to_waiter.is_closed());
    let mut i = 0;
    while i < inner.queue.len() {
        let job = &inner.queue[i].placement;
        let pick = inner
            .conns
            .iter()
            .filter(|(_, c)| eligible(c.info.scope, &c.info.labels, job))
            .map(|(id, c)| (active(inner, *id), c.info.name.clone(), *id))
            .filter(|(busy, _, id)| inner.conns.get(id).is_some_and(|c| *busy < c.info.capacity))
            .min();
        let Some((_, name, runner_id)) = pick else {
            i += 1;
            continue;
        };
        let Some(waiting) = inner.queue.remove(i) else {
            break;
        };
        let lease = Uuid::new_v4();
        let (tx, msgs) = mpsc::unbounded_channel();
        let assigned = Assigned {
            runner: RunnerRef {
                id: runner_id,
                name,
                lease,
            },
            msgs,
        };
        if waiting.reply.send(assigned).is_ok() {
            inner.leases.insert(
                lease,
                LeaseEntry {
                    runner_id,
                    to_waiter: tx,
                },
            );
        }
    }
}

#[cfg(test)]
#[path = "hub_tests.rs"]
mod tests;
