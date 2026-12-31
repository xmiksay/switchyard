//! The k8s pool in the hub (roadmap Fáze 9, Rozhodnutí 9). [`attach`] makes sure the pool's
//! system `runners` row exists and connects it to the hub as a runner of capacity
//! `SY_K8S_CAPACITY` that takes exactly the jobs with an image; what the hub sends that "runner"
//! goes to [`run`] instead of a WebSocket. Each `lease` becomes its own launcher task
//! ([`super::lease`]: a Job, its token, its start); `cancel` and `input` go to that task, and the
//! hub's `close` (a revoke, a delete, the sweep) ends every one of them, deleting their Jobs.
//! Every [`RECONCILE_EVERY`] (and once at attach) [`super::reconcile`] deletes the pool's Jobs no
//! lease holds.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::model::Scope;
use crate::runner::Hub;
use crate::runner::hub::{ConnInfo, ConnMsg};
use crate::runner::protocol::{ErrorCode, ServerFrame};
use crate::server::state::AppState;
use crate::store::RunStore;

use super::K8s;

/// How often the pool's Jobs are reconciled with the hub's leases.
pub const RECONCILE_EVERY: Duration = Duration::from_secs(60);

/// What one pool's tasks share.
pub struct Pool {
    pub k8s: Arc<K8s>,
    pub hub: Arc<Hub>,
    pub runs: RunStore,
    /// The pool's `runners` row.
    pub id: Uuid,
    pub lease_ttl: Duration,
    /// Where a pod connects (`SY_K8S_SERVER_URL`, else `SY_BASE_URL`).
    pub server_url: crate::config::LoggedUrl,
}

/// Connects the pool to the hub and starts its loop; `None` when k8s is off, the pool's row is
/// revoked, or it is connected already.
pub async fn attach(state: &AppState) -> Option<JoinHandle<()>> {
    let k8s = state.k8s.clone()?;
    let row = match state.stores().runner().ensure_k8s_pool().await {
        Ok(row) => row,
        Err(e) => {
            tracing::error!(error = %e, "k8s: the pool's runner row could not be made");
            crate::observe::sweep_error(crate::observe::Sweep::K8s);
            return None;
        }
    };
    if !row.usable(chrono::Utc::now()) {
        tracing::warn!(runner_id = %row.id, "k8s: the pool is revoked; delete it to start it again");
        return None;
    }
    let (tx, rx) = mpsc::unbounded_channel();
    let info = ConnInfo {
        name: row.name.clone(),
        scope: Scope::Space,
        labels: Default::default(),
        capacity: k8s.cfg.capacity,
        k8s: true,
    };
    state.hub.connect(row.id, info, tx)?;
    k8s.set_pool(row.id);
    let pool = Arc::new(Pool {
        server_url: k8s
            .cfg
            .server_url
            .clone()
            .unwrap_or_else(|| state.cfg.base_url.clone()),
        k8s,
        hub: state.hub.clone(),
        runs: state.stores().run(),
        id: row.id,
        lease_ttl: state.cfg.runners.lease_ttl,
    });
    tracing::info!(runner_id = %row.id, namespace = %pool.k8s.cfg.namespace, "k8s: the pool is attached");
    Some(tokio::spawn(run(pool, rx)))
}

/// The pool's loop: until the hub closes it.
pub async fn run(pool: Arc<Pool>, mut rx: mpsc::UnboundedReceiver<ConnMsg>) {
    let mut leases: BTreeMap<Uuid, mpsc::UnboundedSender<ConnMsg>> = BTreeMap::new();
    let mut reconcile = tokio::time::interval(RECONCILE_EVERY);
    // Reconciling (a list and a delete per orphan, each against the API) runs beside the loop,
    // never in it: leases, cancels and input keep flowing. One at a time.
    let mut sweeping: Option<tokio::task::JoinHandle<usize>> = None;
    loop {
        tokio::select! {
            msg = rx.recv() => {
                let (code, why) = match msg {
                    Some(ConnMsg::Frame(frame)) => {
                        route(&pool, &mut leases, frame);
                        continue;
                    }
                    Some(ConnMsg::Close(code, why)) => (code, why),
                    None => (ErrorCode::Revoked, "the pool was disconnected".to_owned()),
                };
                // Every lease ends with the pool: their tasks delete their Jobs.
                for tx in leases.values() {
                    let _ = tx.send(ConnMsg::Close(code, why.clone()));
                }
                tracing::warn!(reason = %why, "k8s: the pool stopped");
                return;
            }
            _ = reconcile.tick() => {
                if sweeping.as_ref().is_none_or(|h| h.is_finished()) {
                    let pool = Arc::clone(&pool);
                    sweeping = Some(tokio::spawn(async move { super::reconcile::once(&pool).await }));
                }
            }
        }
    }
}

fn route(
    pool: &Arc<Pool>,
    leases: &mut BTreeMap<Uuid, mpsc::UnboundedSender<ConnMsg>>,
    frame: ServerFrame,
) {
    leases.retain(|_, tx| !tx.is_closed());
    let lease = match &frame {
        ServerFrame::Lease { lease, .. } => {
            let (tx, ctl) = mpsc::unbounded_channel();
            leases.insert(*lease, tx);
            tokio::spawn(super::lease::run(Arc::clone(pool), frame, ctl));
            return;
        }
        ServerFrame::Cancel { lease }
        | ServerFrame::Input { lease, .. }
        | ServerFrame::MemoryAck { lease, .. } => *lease,
        _ => return,
    };
    if let Some(tx) = leases.get(&lease) {
        let _ = tx.send(ConnMsg::Frame(frame));
    }
}
