//! The k8s Job runner (roadmap Fáze 9, Rozhodnutí 9): one global pool from the environment
//! ([`config`]). A definition with `runner.image` runs in a Job of that image and only there.
//!
//! The pool is a runner of the hub ([`pool`]): its system `runners` row (`kind = k8s`) is
//! connected at start with the capacity `SY_K8S_CAPACITY`, and each lease it gets becomes a Job
//! ([`lease`]) whose pod runs `switchyard-runner job` with a one-shot token ([`tokens`]) and
//! connects to `/runner/connect` like any runner. [`reconcile`] deletes the Jobs no lease holds.
//! The API sits behind [`api::K8sApi`] ([`rest::RestK8s`]: five calls over `reqwest`, no `kube`);
//! [`spec`] builds the Job and its token Secret.

pub mod api;
pub mod config;
pub mod lease;
pub mod pool;
pub mod reconcile;
pub mod rest;
pub mod spec;
pub mod tokens;

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use uuid::Uuid;

pub use config::K8sConfig;

/// The k8s pool of this server: its settings, its API, its job tokens and, once attached, its
/// `runners` row.
pub struct K8s {
    pub cfg: K8sConfig,
    pub api: Arc<dyn api::K8sApi>,
    pub tokens: tokens::JobTokens,
    pool: Mutex<Option<Uuid>>,
}

impl K8s {
    pub fn new(cfg: K8sConfig, api: Arc<dyn api::K8sApi>) -> Self {
        Self {
            cfg,
            api,
            tokens: tokens::JobTokens::default(),
            pool: Mutex::new(None),
        }
    }

    /// The pool's runner row, once attached.
    pub fn pool_id(&self) -> Option<Uuid> {
        *self.pool.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn set_pool(&self, id: Uuid) {
        *self.pool.lock().unwrap_or_else(|p| p.into_inner()) = Some(id);
    }
}

/// Why a Job did not start (`switchyard_k8s_start_failures_total{reason}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartFailure {
    /// RBAC refused creating the Job or its Secret.
    Forbidden,
    /// Any other API failure.
    Api,
    /// The pod failed (a bad image, a failed init container, …).
    Pod,
    /// It did not connect within the start timeout.
    Timeout,
}

impl StartFailure {
    pub const ALL: [StartFailure; 4] = [
        StartFailure::Forbidden,
        StartFailure::Api,
        StartFailure::Pod,
        StartFailure::Timeout,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            StartFailure::Forbidden => "forbidden",
            StartFailure::Api => "api",
            StartFailure::Pod => "pod",
            StartFailure::Timeout => "timeout",
        }
    }
}

// Process-wide on purpose, like the sweep counters: a counter only grows.
static START_FAILURES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

pub fn count_start_failure(why: StartFailure) {
    START_FAILURES[why as usize].fetch_add(1, Ordering::Relaxed);
}

pub fn start_failures(why: StartFailure) -> u64 {
    START_FAILURES[why as usize].load(Ordering::Relaxed)
}
