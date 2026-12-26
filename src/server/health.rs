//! `GET /healthz` and `GET /metrics` (roadmap Fáze H), outside `/api` and its session.
//!
//! `/healthz` takes no credential: the database answers a ping within 2 s and this process still
//! holds the leader lock (`db::Leader`, also within 2 s) — `200 {"status":"ok"}`, else `503` naming what failed.
//! A load balancer or k8s probe needs nothing more, and it says nothing about the definitions.
//!
//! `/metrics` is Prometheus text exposition, served only with `SY_METRICS_TOKEN` (`404` without
//! it) to `Authorization: Bearer <token>` (compared in constant time). Written by hand: a few
//! gauges and counters do not need a metrics crate. With the k8s pool (Fáze 9) it also reports
//! the pool's Jobs and why Jobs did not start.

use std::fmt::Write as _;
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::k8s::{StartFailure, start_failures};
use crate::observe::{Sweep, sweep_errors};
use crate::server::state::AppState;

const PING_TIMEOUT: Duration = Duration::from_secs(2);

pub async fn healthz(State(state): State<AppState>) -> Response {
    let db = matches!(
        tokio::time::timeout(PING_TIMEOUT, state.db.ping()).await,
        Ok(Ok(()))
    );
    let leader = leader_held(&state).await;
    if db && leader {
        (StatusCode::OK, axum::Json(json!({"status": "ok"}))).into_response()
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(json!({"db": db, "leader": leader})),
        )
            .into_response()
    }
}

pub async fn metrics(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(token) = &state.cfg.metrics_token else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let presented = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default();
    if !crate::secret::ct_eq_hashed(presented.as_bytes(), token.expose_for_signature()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let leader = leader_held(&state).await;
    let stores = state.stores();
    let (runs, pending) = match (
        stores.run().active_counts().await,
        stores.delivery().pending_total().await,
    ) {
        (Ok(r), Ok(p)) => (r, p),
        (Err(e), _) | (_, Err(e)) => {
            tracing::error!(error = %e, "metrics: reading the counts failed");
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    };
    let snapshot = Snapshot {
        leader,
        runs: ["queued", "dispatched", "running"].map(|s| (s, runs.get(s).copied().unwrap_or(0))),
        deliveries_pending: pending,
        runners_connected: state.hub.connected().len(),
        runner_queue: state.hub.queued(),
        sweep_errors: Sweep::ALL.map(|s| (s.as_str(), sweep_errors(s))),
        k8s_jobs: state
            .k8s
            .as_ref()
            .and_then(|k| k.pool_id())
            .map(|pool| state.hub.status(pool).1),
        k8s_start_failures: StartFailure::ALL.map(|f| (f.as_str(), start_failures(f))),
    };
    (
        [(header::CONTENT_TYPE, "text/plain; version=0.0.4")],
        snapshot.render(),
    )
        .into_response()
}

/// Whether this process holds the leader lock, answered within [`PING_TIMEOUT`]: the check runs
/// on the leader's one-connection session, which a reconnect can hold far longer than a probe
/// waits. A timeout reads as "not held".
async fn leader_held(state: &AppState) -> bool {
    match &state.leader {
        Some(l) => tokio::time::timeout(PING_TIMEOUT, l.held())
            .await
            .unwrap_or(false),
        // Nothing serves without a leader; a state without one is a test's.
        None => true,
    }
}

/// What one scrape reports.
struct Snapshot {
    leader: bool,
    runs: [(&'static str, i64); 3],
    deliveries_pending: i64,
    runners_connected: usize,
    runner_queue: usize,
    sweep_errors: [(&'static str, u64); 6],
    /// The k8s pool's Jobs now (`None`: no pool attached).
    k8s_jobs: Option<usize>,
    k8s_start_failures: [(&'static str, u64); 4],
}

impl Snapshot {
    fn render(&self) -> String {
        let mut out = String::new();
        let mut metric = |name: &str, kind: &str, help: &str, samples: &[(String, String)]| {
            let _ = writeln!(out, "# HELP {name} {help}\n# TYPE {name} {kind}");
            for (labels, value) in samples {
                let _ = writeln!(out, "{name}{labels} {value}");
            }
        };
        let one = |v: String| vec![(String::new(), v)];
        metric(
            "switchyard_build_info",
            "gauge",
            "The running build.",
            &[(
                format!(
                    "{{version=\"{}\",commit=\"{}\"}}",
                    crate::version::VERSION,
                    crate::version::COMMIT
                ),
                "1".into(),
            )],
        );
        metric(
            "switchyard_leader",
            "gauge",
            "1 while this process holds the leader lock.",
            &one(u8::from(self.leader).to_string()),
        );
        metric(
            "switchyard_runs_active",
            "gauge",
            "Runs not yet ended, by status.",
            &self
                .runs
                .map(|(s, n)| (format!("{{status=\"{s}\"}}"), n.to_string())),
        );
        metric(
            "switchyard_hook_deliveries_pending",
            "gauge",
            "Hook deliveries waiting for a run.",
            &one(self.deliveries_pending.to_string()),
        );
        metric(
            "switchyard_runners_connected",
            "gauge",
            "Runners with a live connection.",
            &one(self.runners_connected.to_string()),
        );
        metric(
            "switchyard_runner_queue",
            "gauge",
            "Jobs waiting for a runner.",
            &one(self.runner_queue.to_string()),
        );
        metric(
            "switchyard_sweep_errors_total",
            "counter",
            "Failures of a background loop since the process started.",
            &self
                .sweep_errors
                .map(|(s, n)| (format!("{{sweep=\"{s}\"}}"), n.to_string())),
        );
        if let Some(jobs) = self.k8s_jobs {
            metric(
                "switchyard_k8s_jobs",
                "gauge",
                "The k8s pool's Jobs (its leases).",
                &one(jobs.to_string()),
            );
            metric(
                "switchyard_k8s_start_failures_total",
                "counter",
                "Jobs that did not start since the process started, by reason.",
                &self
                    .k8s_start_failures
                    .map(|(r, n)| (format!("{{reason=\"{r}\"}}"), n.to_string())),
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_prometheus_text() {
        let text = Snapshot {
            leader: true,
            runs: [("queued", 2), ("dispatched", 0), ("running", 1)],
            deliveries_pending: 3,
            runners_connected: 1,
            runner_queue: 4,
            sweep_errors: Sweep::ALL.map(|s| (s.as_str(), 0)),
            k8s_jobs: None,
            k8s_start_failures: StartFailure::ALL.map(|f| (f.as_str(), 0)),
        }
        .render();
        assert!(!text.contains("switchyard_k8s"), "no pool, no k8s metrics");
        assert!(text.contains("# TYPE switchyard_runs_active gauge\n"));
        assert!(text.contains("switchyard_runs_active{status=\"queued\"} 2\n"));
        assert!(text.contains("switchyard_leader 1\n"));
        assert!(text.contains("switchyard_hook_deliveries_pending 3\n"));
        assert!(text.contains("switchyard_runner_queue 4\n"));
        assert!(text.contains("switchyard_sweep_errors_total{sweep=\"hooks\"} 0\n"));
        assert!(text.contains("switchyard_build_info{version=\""));
        assert!(text.contains("switchyard_sweep_errors_total{sweep=\"k8s\"} 0\n"));
    }

    #[test]
    fn renders_the_k8s_pool() {
        let text = Snapshot {
            leader: true,
            runs: [("queued", 0), ("dispatched", 0), ("running", 0)],
            deliveries_pending: 0,
            runners_connected: 1,
            runner_queue: 0,
            sweep_errors: Sweep::ALL.map(|s| (s.as_str(), 0)),
            k8s_jobs: Some(2),
            k8s_start_failures: StartFailure::ALL.map(|f| (f.as_str(), 1)),
        }
        .render();
        assert!(text.contains("switchyard_k8s_jobs 2\n"), "{text}");
        assert!(text.contains("switchyard_k8s_start_failures_total{reason=\"timeout\"} 1\n"));
    }
}
