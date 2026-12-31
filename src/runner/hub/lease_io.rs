//! The frames about one lease (split from `hub/mod.rs`, Fáze 8): releasing and losing a lease,
//! routing a runner's frame to the lease's waiter only when the lease is that runner's (R6/T12),
//! and a session's `input` or a memory ack sent only to the runner that holds the lease.

use std::collections::BTreeSet;

use uuid::Uuid;

use super::{ConnMsg, Hub, LeaseMsg, Route, dispatch};
use crate::runner::protocol::ServerFrame;

impl Hub {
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

    /// Sends one message for a session's stdin to the runner holding `lease` — no other.
    /// `false` when the lease is gone or its runner has no live connection.
    pub fn send_input(&self, lease: Uuid, seq: u64, text: String) -> bool {
        self.send_lease(lease, ServerFrame::Input { lease, seq, text })
    }

    /// Sends `frame` about `lease` (a session's `input`, a `memory_ack`) to the runner holding
    /// the lease — no other. `false` when the lease is gone or its runner has no live connection.
    pub fn send_lease(&self, lease: Uuid, frame: ServerFrame) -> bool {
        let inner = self.lock();
        let Some(l) = inner.leases.get(&lease) else {
            return false;
        };
        inner
            .conns
            .get(&l.runner_id)
            .is_some_and(|c| c.tx.send(ConnMsg::Frame(frame)).is_ok())
    }
}
