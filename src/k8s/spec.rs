//! The objects the pool creates per lease (roadmap Fáze 9), as plain JSON: the Job and the
//! Secret holding its one-shot token. Pure, checked by golden tests.
//!
//! The Job: `backoffLimit: 0`, `restartPolicy: Never`, an `activeDeadlineSeconds` past the
//! server's own watchdog and `ttlSecondsAfterFinished` as backstops; Pod Security `restricted`
//! (non-root uid 10001, `RuntimeDefault` seccomp, no privilege escalation, every capability
//! dropped, a read-only root); the pods' own ServiceAccount without its token mounted and
//! without Service links. The init container (the static runner image) copies the runner into
//! the `sy-bin` emptyDir; the definition's image runs it in `job` mode with the token from the
//! Secret. Only an agent's Job mounts the operator's Claude Secret (`envFrom`).
//!
//! The Secret is owned by the Job (`ownerReferences`), so it goes when the Job goes. It is created
//! after the Job (it needs the Job's uid); until it exists the kubelet retries the container.

use std::time::Duration;

use serde_json::{Value, json};
use uuid::Uuid;

use super::K8sConfig;
use super::api::{JobRef, LEASE_LABEL, MANAGED_BY, POOL_LABEL, RUN_LABEL};

/// The pods' uid and gid (the images' convention, `runAsNonRoot` verifiable without passwd).
const UID: i64 = 10001;
/// Slack past the server's own window before the Job's deadline ends a pod.
const DEADLINE_SLACK: Duration = Duration::from_secs(60);
/// How long a finished Job stays if the pool never deleted it.
const TTL_AFTER_FINISHED: u64 = 600;
/// The Secret's key holding the token.
pub const TOKEN_KEY: &str = "token";

/// One lease's Job.
pub struct JobRequest<'a> {
    pub pool: Uuid,
    pub lease: Uuid,
    pub run_id: Uuid,
    pub image: &'a str,
    /// An agent's job (the Claude Secret is mounted).
    pub agent: bool,
    pub max_duration: Duration,
    /// Where the pod connects (`SY_K8S_SERVER_URL`, else `SY_BASE_URL`).
    pub server_url: &'a str,
}

/// The Job's (and its Secret's) name: `sy-` + the lease.
pub fn job_name(lease: Uuid) -> String {
    format!("sy-{}", lease.simple())
}

fn labels(pool: Uuid, lease: Uuid, run_id: Option<Uuid>) -> Value {
    let mut l = json!({
        MANAGED_BY.0: MANAGED_BY.1,
        POOL_LABEL: pool.to_string(),
        LEASE_LABEL: lease.to_string(),
    });
    if let Some(run) = run_id {
        l[RUN_LABEL] = json!(run.to_string());
    }
    l
}

/// Every Job of `pool` (a label selector).
pub fn pool_selector(pool: Uuid) -> String {
    format!("{}={},{POOL_LABEL}={pool}", MANAGED_BY.0, MANAGED_BY.1)
}

fn container_security() -> Value {
    json!({
        "allowPrivilegeEscalation": false,
        "capabilities": {"drop": ["ALL"]},
        "readOnlyRootFilesystem": true,
        "runAsNonRoot": true,
    })
}

/// The `sy-bin` and `tmp` emptyDirs' size limits, in MiB.
const SY_BIN_MIB: u64 = 128;
const TMP_MIB: u64 = 256;
/// Room in the pod's ephemeral-storage for container logs, on top of the volumes.
const HEADROOM_MIB: u64 = 256;

/// The pod's ephemeral-storage (the main container's request = limit): the `work` volume
/// (`SY_K8S_EPHEMERAL_STORAGE`) plus `sy-bin`, `tmp` and `HEADROOM_MIB`, so a full `/work`
/// fails inside the command (`ENOSPC`) and is never an eviction of the whole pod.
pub fn pod_ephemeral_storage(cfg: &K8sConfig) -> String {
    // `K8sConfig::from_lookup` refuses a value `quantity_mib` cannot read.
    let work = super::config::quantity_mib(&cfg.ephemeral_storage).unwrap_or_default();
    format!(
        "{}Mi",
        work.saturating_add(SY_BIN_MIB + TMP_MIB + HEADROOM_MIB)
    )
}

pub fn job(cfg: &K8sConfig, req: &JobRequest) -> Value {
    let name = job_name(req.lease);
    let deadline = cfg.start_timeout + req.max_duration + DEADLINE_SLACK;
    let resources = json!({
        "cpu": cfg.cpu,
        "memory": cfg.memory,
        "ephemeral-storage": pod_ephemeral_storage(cfg),
    });
    let mut main = json!({
        "name": "job",
        "image": req.image,
        "command": ["/sy/bin/switchyard-runner", "job"],
        "env": [
            {"name": "SY_RUNNER_SERVER", "value": req.server_url},
            {"name": "SY_RUNNER_WORKDIR", "value": "/work"},
            {"name": "HOME", "value": "/tmp"},
            {"name": "SY_RUNNER_JOB_TOKEN",
             "valueFrom": {"secretKeyRef": {"name": name, "key": TOKEN_KEY}}},
        ],
        "resources": {"requests": resources, "limits": resources},
        "securityContext": container_security(),
        "volumeMounts": [
            {"name": "sy-bin", "mountPath": "/sy/bin", "readOnly": true},
            {"name": "work", "mountPath": "/work"},
            {"name": "tmp", "mountPath": "/tmp"},
        ],
    });
    if req.agent
        && let Some(secret) = &cfg.claude_secret
    {
        main["envFrom"] = json!([{"secretRef": {"name": secret, "optional": true}}]);
    }
    let pull: Vec<Value> = cfg
        .image_pull_secrets
        .iter()
        .map(|n| json!({"name": n}))
        .collect();
    json!({
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {"name": name, "labels": labels(req.pool, req.lease, Some(req.run_id))},
        "spec": {
            "backoffLimit": 0,
            "activeDeadlineSeconds": deadline.as_secs(),
            "ttlSecondsAfterFinished": TTL_AFTER_FINISHED,
            "template": {
                "metadata": {"labels": labels(req.pool, req.lease, Some(req.run_id))},
                "spec": {
                    "restartPolicy": "Never",
                    "serviceAccountName": cfg.job_service_account,
                    "automountServiceAccountToken": false,
                    "enableServiceLinks": false,
                    "terminationGracePeriodSeconds": 10,
                    "imagePullSecrets": pull,
                    "securityContext": {
                        "runAsNonRoot": true,
                        "runAsUser": UID,
                        "runAsGroup": UID,
                        "fsGroup": UID,
                        "seccompProfile": {"type": "RuntimeDefault"},
                    },
                    "initContainers": [{
                        "name": "install-runner",
                        "image": cfg.runner_image,
                        "command": ["/switchyard-runner", "install", "/sy/bin"],
                        "resources": {
                            "requests": {"cpu": "50m", "memory": "32Mi"},
                            "limits": {"cpu": "200m", "memory": "64Mi"},
                        },
                        "securityContext": container_security(),
                        "volumeMounts": [{"name": "sy-bin", "mountPath": "/sy/bin"}],
                    }],
                    "containers": [main],
                    "volumes": [
                        {"name": "sy-bin", "emptyDir": {"sizeLimit": format!("{SY_BIN_MIB}Mi")}},
                        {"name": "work", "emptyDir": {"sizeLimit": cfg.ephemeral_storage}},
                        {"name": "tmp", "emptyDir": {"sizeLimit": format!("{TMP_MIB}Mi")}},
                    ],
                },
            },
        },
    })
}

/// The Secret with the lease's job token, owned by its Job.
pub fn secret(pool: Uuid, lease: Uuid, token: &str, owner: &JobRef) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "type": "Opaque",
        "metadata": {
            "name": job_name(lease),
            "labels": labels(pool, lease, None),
            "ownerReferences": [{
                "apiVersion": "batch/v1",
                "kind": "Job",
                "name": owner.name,
                "uid": owner.uid,
                "controller": true,
                "blockOwnerDeletion": true,
            }],
        },
        "stringData": {TOKEN_KEY: token},
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(agent: bool) -> JobRequest<'static> {
        JobRequest {
            pool: Uuid::nil(),
            lease: Uuid::from_u128(1),
            run_id: Uuid::from_u128(2),
            image: "busybox:1.36",
            agent,
            max_duration: Duration::from_secs(30),
            server_url: "https://sy.example.com",
        }
    }

    fn cfg() -> K8sConfig {
        let mut c = K8sConfig::for_tests(2);
        c.claude_secret = Some("claude".into());
        c.image_pull_secrets = vec!["ghcr".into()];
        c
    }

    #[test]
    fn the_job_is_restricted_and_bounded() {
        let j = job(&cfg(), &req(false));
        let name = "sy-00000000000000000000000000000001";
        assert_eq!(j["metadata"]["name"], json!(name));
        assert_eq!(j["metadata"]["labels"][MANAGED_BY.0], json!("switchyard"));
        assert_eq!(
            j["metadata"]["labels"][RUN_LABEL],
            json!(Uuid::from_u128(2).to_string())
        );
        let spec = &j["spec"];
        assert_eq!(spec["backoffLimit"], json!(0));
        // start 300 s + max 30 s + slack 60 s.
        assert_eq!(spec["activeDeadlineSeconds"], json!(390));
        let pod = &spec["template"]["spec"];
        assert_eq!(pod["restartPolicy"], json!("Never"));
        assert_eq!(pod["automountServiceAccountToken"], json!(false));
        assert_eq!(pod["enableServiceLinks"], json!(false));
        assert_eq!(pod["serviceAccountName"], json!("switchyard-job"));
        assert_eq!(pod["securityContext"]["runAsUser"], json!(10001));
        assert_eq!(pod["imagePullSecrets"], json!([{"name": "ghcr"}]));
        let main = &pod["containers"][0];
        assert_eq!(main["image"], json!("busybox:1.36"));
        assert_eq!(main["command"], json!(["/sy/bin/switchyard-runner", "job"]));
        assert_eq!(
            main["securityContext"]["capabilities"]["drop"],
            json!(["ALL"])
        );
        assert_eq!(
            main["securityContext"]["readOnlyRootFilesystem"],
            json!(true)
        );
        assert_eq!(main["resources"]["requests"], main["resources"]["limits"]);
        // work 4Gi + sy-bin 128Mi + tmp 256Mi + headroom 256Mi.
        assert_eq!(
            main["resources"]["limits"]["ephemeral-storage"],
            json!("4736Mi")
        );
        assert_eq!(
            pod["volumes"],
            json!([
                {"name": "sy-bin", "emptyDir": {"sizeLimit": "128Mi"}},
                {"name": "work", "emptyDir": {"sizeLimit": "4Gi"}},
                {"name": "tmp", "emptyDir": {"sizeLimit": "256Mi"}},
            ])
        );
        assert!(
            main.get("envFrom").is_none(),
            "a command gets no Claude Secret"
        );
        let token = main["env"]
            .as_array()
            .and_then(|e| e.iter().find(|v| v["name"] == "SY_RUNNER_JOB_TOKEN"))
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            token["valueFrom"]["secretKeyRef"],
            json!({"name": name, "key": "token"})
        );
        let init = &pod["initContainers"][0];
        assert_eq!(
            init["command"],
            json!(["/switchyard-runner", "install", "/sy/bin"])
        );
        assert!(
            init["image"]
                .as_str()
                .unwrap_or_default()
                .contains("switchyard-runner")
        );
    }

    #[test]
    fn only_an_agent_mounts_the_claude_secret() {
        let j = job(&cfg(), &req(true));
        assert_eq!(
            j["spec"]["template"]["spec"]["containers"][0]["envFrom"],
            json!([{"secretRef": {"name": "claude", "optional": true}}])
        );
        let mut no_secret = cfg();
        no_secret.claude_secret = None;
        let j = job(&no_secret, &req(true));
        assert!(
            j["spec"]["template"]["spec"]["containers"][0]
                .get("envFrom")
                .is_none()
        );
    }

    #[test]
    fn the_secret_is_owned_by_its_job() {
        let owner = JobRef {
            name: "sy-x".into(),
            uid: "uid-1".into(),
        };
        let s = secret(Uuid::nil(), Uuid::from_u128(1), "sy_job_abc", &owner);
        assert_eq!(s["stringData"]["token"], json!("sy_job_abc"));
        let owners = &s["metadata"]["ownerReferences"][0];
        assert_eq!(owners["uid"], json!("uid-1"));
        assert_eq!(owners["kind"], json!("Job"));
        assert_eq!(owners["controller"], json!(true));
        assert_eq!(
            pool_selector(Uuid::nil()),
            format!(
                "app.kubernetes.io/managed-by=switchyard,switchyard.io/pool={}",
                Uuid::nil()
            )
        );
    }
}
