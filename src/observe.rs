//! Tracing setup and the request-logging middleware.
//!
//! The span field list is an allowlist, not a filter. Nothing here ever records a header:
//! `Authorization` is the whole of I4 on the inbound side, and a span that records "all
//! headers minus a deny list" is one header name away from leaking a credential.

use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use tracing::Span;
use tracing_subscriber::EnvFilter;

const DEFAULT_FILTER: &str = "switchyard=info,tower_http=info,sea_orm=warn,sqlx=warn,info";

pub fn init_tracing() {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

/// Span for an inbound request. The query string is deliberately dropped — a query can carry
/// caller-supplied values, and this line goes to a log that outlives the request.
pub fn make_span(req: &Request) -> Span {
    tracing::info_span!(
        "http",
        method = %req.method(),
        path = %req.uri().path(),
        status = tracing::field::Empty,
        ms = tracing::field::Empty,
    )
}

pub async fn log_slow_request(req: Request, next: Next) -> Response {
    let started = Instant::now();
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let resp = next.run(req).await;
    let ms = started.elapsed().as_millis();
    let span = Span::current();
    span.record("status", resp.status().as_u16());
    span.record("ms", ms as u64);
    if ms >= SLOW_MS {
        tracing::warn!(%method, %path, ms, status = resp.status().as_u16(), "slow request");
    }
    resp
}

const SLOW_MS: u128 = 1_000;

/// The background loops whose failures `/metrics` counts (`switchyard_sweep_errors_total`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sweep {
    Retention,
    Runs,
    Runners,
    Hooks,
    Schedules,
    /// The k8s pool: its row, reconciling its Jobs (Fáze 9).
    K8s,
}

impl Sweep {
    pub const ALL: [Sweep; 6] = [
        Sweep::Retention,
        Sweep::Runs,
        Sweep::Runners,
        Sweep::Hooks,
        Sweep::Schedules,
        Sweep::K8s,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Sweep::Retention => "retention",
            Sweep::Runs => "runs",
            Sweep::Runners => "runners",
            Sweep::Hooks => "hooks",
            Sweep::Schedules => "schedules",
            Sweep::K8s => "k8s",
        }
    }
}

// Process-wide on purpose: a counter only grows, and every loop of this process feeds it.
static SWEEP_ERRORS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Counts one failure of a background loop, next to its `tracing::error!`.
pub fn sweep_error(sweep: Sweep) {
    SWEEP_ERRORS[sweep as usize].fetch_add(1, Ordering::Relaxed);
}

/// How many failures `sweep` has had since the process started.
pub fn sweep_errors(sweep: Sweep) -> u64 {
    SWEEP_ERRORS[sweep as usize].load(Ordering::Relaxed)
}
