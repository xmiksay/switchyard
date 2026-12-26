//! Reconcile (roadmap Fáze 9): the pool's Jobs (`managed-by=switchyard`, this pool's id) whose
//! lease the hub does not hold are deleted — what a restart, a lost leader or a failed delete left
//! behind. Jobs of other installations (another pool id) are left alone. One `list` per pass, at
//! attach and every `RECONCILE_EVERY`; a failure counts as `sweep="k8s"`.

use std::collections::BTreeSet;

use super::pool::Pool;
use super::spec;

/// One pass; returns how many Jobs it deleted.
pub async fn once(pool: &Pool) -> usize {
    let jobs = match pool.k8s.api.list_jobs(&spec::pool_selector(pool.id)).await {
        Ok(jobs) => jobs,
        Err(e) => {
            tracing::error!(error = %e, "k8s reconcile: listing the pool's Jobs failed");
            crate::observe::sweep_error(crate::observe::Sweep::K8s);
            return 0;
        }
    };
    let leases: BTreeSet<_> = jobs.iter().filter_map(|j| j.lease).collect();
    let (held, _) = pool.hub.held(pool.id, &leases);
    let mut deleted = 0;
    for job in jobs {
        if job.lease.is_some_and(|l| held.contains(&l)) {
            continue;
        }
        match pool.k8s.api.delete_job(&job.name).await {
            Ok(()) => {
                deleted += 1;
                tracing::info!(job = %job.name, "k8s reconcile: an orphaned Job deleted");
            }
            Err(e) => {
                tracing::error!(job = %job.name, error = %e, "k8s reconcile: deleting a Job failed");
                crate::observe::sweep_error(crate::observe::Sweep::K8s);
            }
        }
    }
    deleted
}
