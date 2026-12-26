//! One lease on the k8s pool (roadmap Fáze 9): mint its job token, create the Job and then the
//! token Secret it owns, and watch the start. Until the pod's runner spends the token with its
//! `hello`, this task renews the lease (an image pull outlasts a lease TTL) and polls the pods
//! every [`POLL`]: a fatal reason (`ErrImagePull`, a failed pod, …) ends the run `spawn_failed`
//! `k8s_start_failed: <reason>`, no `hello` within the start timeout `k8s_start_timeout`. Once
//! the pod is connected its own session renews and reports the lease; when that session ends
//! without a `finish` the run is `interrupted` (`runner_lost`) at once. A `cancel` reaches the pod,
//! `input` too, and however this task ends, its token goes and its Job is deleted.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::runner::hub::{ConnMsg, LeaseMsg};
use crate::runner::protocol::{JobMain, JobResult, ServerFrame};

use super::api::{K8sError, start_failure, waiting_reason};
use super::pool::Pool;
use super::spec::{self, JobRequest};
use super::tokens::{self, Handover};
use super::{StartFailure, count_start_failure};

/// How often a starting Job's pods are looked at.
pub const POLL: Duration = Duration::from_secs(2);

/// However the lease's task ends: its token is forgotten and its Job deleted.
struct Cleanup {
    pool: Arc<Pool>,
    lease: Uuid,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        self.pool.k8s.tokens.remove(self.lease);
        let pool = Arc::clone(&self.pool);
        let name = spec::job_name(self.lease);
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                if let Err(e) = pool.k8s.api.delete_job(&name).await {
                    // Reconcile retries it.
                    tracing::warn!(job = %name, error = %e, "k8s: deleting a Job failed");
                }
            });
        }
    }
}

/// Ends the lease's run `spawn_failed` with `message`.
fn fail(pool: &Pool, lease: Uuid, kind: StartFailure, message: String) {
    count_start_failure(kind);
    tracing::warn!(%lease, %message, "k8s: a Job did not start");
    pool.hub.route(
        pool.id,
        lease,
        LeaseMsg::Finish(JobResult::SpawnFailed { message }),
    );
}

fn create_failed(pool: &Pool, what: &str, e: &K8sError) -> (StartFailure, String) {
    match e {
        K8sError::Forbidden(m) => (
            StartFailure::Forbidden,
            format!(
                "k8s_start_failed: RBAC: the server may not create {what} in namespace {} ({m})",
                pool.k8s.cfg.namespace
            ),
        ),
        e => (
            StartFailure::Api,
            format!("k8s_start_failed: creating the {what}: {e}"),
        ),
    }
}

pub async fn run(pool: Arc<Pool>, frame: ServerFrame, mut ctl: mpsc::UnboundedReceiver<ConnMsg>) {
    let ServerFrame::Lease {
        lease,
        run_id,
        image,
        main,
        max_duration_ms,
        ..
    } = &frame
    else {
        return;
    };
    let (lease, run_id) = (*lease, *run_id);
    let _cleanup = Cleanup {
        pool: Arc::clone(&pool),
        lease,
    };
    let Some(image) = image.clone() else {
        let message = "k8s_start_failed: the job has no image".to_owned();
        return fail(&pool, lease, StartFailure::Api, message);
    };
    let cfg = &pool.k8s.cfg;
    let job = spec::job(
        cfg,
        &JobRequest {
            pool: pool.id,
            lease,
            run_id,
            image: &image,
            agent: matches!(main, JobMain::Agent(_)),
            max_duration: Duration::from_millis(*max_duration_ms),
            server_url: &pool.server_url,
        },
    );
    let token = tokens::mint();
    let (pod_tx, pod_rx) = mpsc::unbounded_channel();
    let (alive, mut gone) = oneshot::channel();
    let deadline = Instant::now() + cfg.start_timeout;
    let handover = Handover {
        frame: frame.clone(),
        rx: pod_rx,
        alive,
    };
    pool.k8s.tokens.insert(&token, lease, deadline, handover);
    let owner = match pool.k8s.api.create_job(&job).await {
        Ok(owner) => owner,
        Err(e) => {
            let (kind, message) = create_failed(&pool, "jobs", &e);
            return fail(&pool, lease, kind, message);
        }
    };
    let secret = spec::secret(pool.id, lease, &token, &owner);
    drop(token);
    if let Err(e) = pool.k8s.api.create_secret(&secret).await {
        let (kind, message) = create_failed(&pool, "secrets", &e);
        return fail(&pool, lease, kind, message);
    }
    drop(secret);
    tracing::info!(%lease, job = %owner.name, "k8s: Job created");

    let mut poll = tokio::time::interval(POLL);
    let mut connected = false;
    let mut last_reason: Option<String> = None;
    loop {
        tokio::select! {
            msg = ctl.recv() => match msg {
                Some(ConnMsg::Frame(f @ ServerFrame::Cancel { .. })) => {
                    let _ = pod_tx.send(ConnMsg::Frame(f));
                    return;
                }
                Some(ConnMsg::Frame(f)) => {
                    let _ = pod_tx.send(ConnMsg::Frame(f));
                }
                Some(ConnMsg::Close(code, why)) => {
                    let _ = pod_tx.send(ConnMsg::Close(code, why));
                    return;
                }
                None => return,
            },
            // The pod's session ended (its `alive` dropped); unspent, the token went first.
            _ = &mut gone => {
                if connected || pool.k8s.tokens.claimed(lease) {
                    pool.hub.lost(lease, "runner_lost");
                }
                return;
            }
            _ = poll.tick(), if !connected => {
                if pool.k8s.tokens.claimed(lease) {
                    connected = true;
                    continue;
                }
                let expires = chrono::Utc::now()
                    + chrono::Duration::from_std(pool.lease_ttl).unwrap_or_else(|_| chrono::Duration::zero());
                if let Err(e) = pool.runs.extend_leases(pool.id, &[lease], expires).await {
                    tracing::error!(error = %e, "k8s: renewing a starting lease failed");
                }
                // A pod may spend its token during the awaits above: only an unspent one is
                // taken back and failed, a spent one is a pod that connected after all.
                if Instant::now() >= deadline {
                    if pool.k8s.tokens.withdraw(lease) {
                        connected = true;
                        continue;
                    }
                    let waited = last_reason.map(|r| format!(" (last: {r})")).unwrap_or_default();
                    let message = format!(
                        "k8s_start_timeout: the pod did not connect within {} s{waited}",
                        cfg.start_timeout.as_secs()
                    );
                    return fail(&pool, lease, StartFailure::Timeout, message);
                }
                match pool.k8s.api.job_pods(&owner.name).await {
                    Ok(pods) => {
                        if let Some(reason) = start_failure(&pods)
                            && !pool.k8s.tokens.withdraw(lease)
                        {
                            let message = format!("k8s_start_failed: {reason}");
                            return fail(&pool, lease, StartFailure::Pod, message);
                        }
                        last_reason = waiting_reason(&pods).or(last_reason);
                    }
                    Err(e) => tracing::warn!(error = %e, "k8s: reading a Job's pods failed"),
                }
            }
        }
    }
}
