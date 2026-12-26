//! The seam to the Kubernetes API (roadmap Fáze 9, design §11): [`K8sApi`] — the five calls the
//! pool needs, nothing else — with [`super::rest::RestK8s`] over the real API and a fake in the
//! integration tests. Every call is in the pool's one namespace (`SY_K8S_NAMESPACE`), which the
//! implementation holds. Pure helpers read a pod's state and decide when a start has failed.

use serde_json::Value;
use uuid::Uuid;

/// The label every object the pool creates carries, and its value.
pub const MANAGED_BY: (&str, &str) = ("app.kubernetes.io/managed-by", "switchyard");
/// The pool (the `runners` row's id), the run and the lease a Job belongs to.
pub const POOL_LABEL: &str = "switchyard.io/pool";
pub const RUN_LABEL: &str = "switchyard.io/run";
pub const LEASE_LABEL: &str = "switchyard.io/lease";

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum K8sError {
    /// RBAC refused the call (`403`).
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("not found")]
    NotFound,
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("the API answered {status}: {message}")]
    Api { status: u16, message: String },
    /// The API could not be reached, or its credentials read.
    #[error("{0}")]
    Io(String),
}

/// A created Job: its name and uid (a Secret's `ownerReference`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRef {
    pub name: String,
    pub uid: String,
}

/// A Job [`K8sApi::list_jobs`] found: its name and the lease its label names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobInfo {
    pub name: String,
    pub lease: Option<Uuid>,
}

/// What a pod of a Job is doing, as far as a start is concerned.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PodState {
    /// `Pending`, `Running`, `Succeeded`, `Failed`, `Unknown`.
    pub phase: String,
    /// The first container (init or not) waiting, and why (`ErrImagePull`, …).
    pub waiting_reason: Option<String>,
    /// The first container that terminated with an error, and why.
    pub terminated_reason: Option<String>,
}

#[async_trait::async_trait]
pub trait K8sApi: Send + Sync {
    async fn create_job(&self, job: &Value) -> Result<JobRef, K8sError>;
    async fn create_secret(&self, secret: &Value) -> Result<(), K8sError>;
    /// Deletes a Job and its pods (background propagation); a missing Job is fine.
    async fn delete_job(&self, name: &str) -> Result<(), K8sError>;
    async fn list_jobs(&self, label_selector: &str) -> Result<Vec<JobInfo>, K8sError>;
    async fn job_pods(&self, job: &str) -> Result<Vec<PodState>, K8sError>;
}

/// A pod object's [`PodState`].
pub fn pod_state(pod: &Value) -> PodState {
    let status = &pod["status"];
    let statuses = ["initContainerStatuses", "containerStatuses"]
        .iter()
        .filter_map(|k| status[*k].as_array())
        .flatten();
    let mut state = PodState {
        phase: status["phase"].as_str().unwrap_or("Unknown").to_owned(),
        ..PodState::default()
    };
    for s in statuses {
        let reason = |k: &str| s["state"][k]["reason"].as_str().map(str::to_owned);
        if state.waiting_reason.is_none() {
            state.waiting_reason = reason("waiting");
        }
        let failed = s["state"]["terminated"]["exitCode"]
            .as_i64()
            .is_some_and(|c| c != 0);
        if state.terminated_reason.is_none() && failed {
            state.terminated_reason = reason("terminated").or_else(|| Some("Error".into()));
        }
    }
    state
}

/// Waiting reasons a pod does not recover from by itself.
const FATAL_WAITING: &[&str] = &[
    "ErrImagePull",
    "ImagePullBackOff",
    "InvalidImageName",
    "ErrImageNeverPull",
    "CreateContainerError",
];

/// Why a Job's start failed for good, given its pods (`None`: still starting, or started). A pod
/// that ended before its runner connected failed too: nothing can connect any more.
pub fn start_failure(pods: &[PodState]) -> Option<String> {
    pods.iter().find_map(|p| {
        if let Some(r) = p
            .waiting_reason
            .as_deref()
            .filter(|r| FATAL_WAITING.contains(r))
        {
            return Some(r.to_owned());
        }
        match p.phase.as_str() {
            "Failed" => Some(
                p.terminated_reason
                    .clone()
                    .unwrap_or_else(|| "PodFailed".into()),
            ),
            "Succeeded" => Some("PodExitedBeforeConnecting".into()),
            _ => None,
        }
    })
}

/// The latest reason a starting Job is waiting for (for a timeout's message).
pub fn waiting_reason(pods: &[PodState]) -> Option<String> {
    pods.iter().find_map(|p| p.waiting_reason.clone())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_pods_state_is_read() {
        let pod = json!({"status": {
            "phase": "Pending",
            "initContainerStatuses": [{"state": {"terminated": {"exitCode": 0, "reason": "Completed"}}}],
            "containerStatuses": [{"state": {"waiting": {"reason": "ErrImagePull"}}}],
        }});
        let s = pod_state(&pod);
        assert_eq!(s.phase, "Pending");
        assert_eq!(s.waiting_reason.as_deref(), Some("ErrImagePull"));
        assert_eq!(s.terminated_reason, None, "exit 0 is no failure");
        assert_eq!(start_failure(&[s]), Some("ErrImagePull".into()));

        let failed = pod_state(&json!({"status": {"phase": "Failed",
            "initContainerStatuses": [{"state": {"terminated": {"exitCode": 1, "reason": "Error"}}}]}}));
        assert_eq!(start_failure(&[failed]), Some("Error".into()));
        assert_eq!(pod_state(&json!({})).phase, "Unknown");
    }

    #[test]
    fn only_fatal_reasons_fail_a_start() {
        let waiting = |r: &str| PodState {
            phase: "Pending".into(),
            waiting_reason: Some(r.into()),
            terminated_reason: None,
        };
        // The token Secret is created after the Job: the kubelet retries until it exists.
        assert_eq!(
            start_failure(&[waiting("CreateContainerConfigError")]),
            None
        );
        assert_eq!(start_failure(&[waiting("ContainerCreating")]), None);
        assert_eq!(
            waiting_reason(&[waiting("ContainerCreating")]).as_deref(),
            Some("ContainerCreating")
        );
        assert_eq!(
            start_failure(&[waiting("ImagePullBackOff")]),
            Some("ImagePullBackOff".into())
        );
        let done = PodState {
            phase: "Succeeded".into(),
            ..PodState::default()
        };
        assert_eq!(
            start_failure(&[done]),
            Some("PodExitedBeforeConnecting".into())
        );
        assert_eq!(start_failure(&[]), None);
    }
}
