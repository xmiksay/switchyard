//! [`FakeK8s`]: the k8s API of the tests (see the module above).

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::Value;
use tokio::task::AbortHandle;
use uuid::Uuid;

use switchyard::exec::CommandConfig;
use switchyard::k8s::api::{JobInfo, JobRef, K8sApi, K8sError, LEASE_LABEL, PodState};
use switchyard::runner::daemon::job_mode::{JobConfig, run};

#[derive(Debug, Clone, Default)]
pub struct Knobs {
    /// The pod never connects; its container waits with this reason (empty: `ContainerCreating`).
    pub never_starts: Option<String>,
    /// Creating the Job fails so.
    pub fail_create: Option<K8sError>,
    /// The pod's task is killed this long after it started.
    pub pod_dies_after: Option<Duration>,
}

pub struct FakeJob {
    pub body: Value,
    pub secret: Option<Value>,
    pod: Option<AbortHandle>,
}

pub struct FakeK8s {
    knobs: Mutex<Knobs>,
    server: Mutex<Option<SocketAddr>>,
    pub jobs: Mutex<BTreeMap<String, FakeJob>>,
    /// `<call> <name>` of every call.
    pub calls: Mutex<Vec<String>>,
    /// The tokens the pods were handed.
    pub tokens: Mutex<Vec<String>>,
    /// Every Secret created.
    pub secrets: Mutex<Vec<Value>>,
    /// Every Job created.
    pub created: Mutex<Vec<Value>>,
}

impl FakeK8s {
    pub fn new(knobs: Knobs) -> Self {
        Self {
            knobs: Mutex::new(knobs),
            server: Mutex::new(None),
            jobs: Mutex::default(),
            calls: Mutex::default(),
            tokens: Mutex::default(),
            secrets: Mutex::default(),
            created: Mutex::default(),
        }
    }

    pub fn set_server(&self, addr: SocketAddr) {
        *self.server.lock().unwrap() = Some(addr);
    }

    pub fn set_knobs(&self, knobs: Knobs) {
        *self.knobs.lock().unwrap() = knobs;
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    pub fn job_names(&self) -> Vec<String> {
        self.jobs.lock().unwrap().keys().cloned().collect()
    }

    /// A Job some earlier process left behind, with these labels.
    pub fn leave(&self, name: &str, labels: Value) {
        let body = serde_json::json!({"metadata": {"name": name, "labels": labels}});
        self.jobs.lock().unwrap().insert(
            name.to_owned(),
            FakeJob {
                body,
                secret: None,
                pod: None,
            },
        );
    }

    fn record(&self, what: String) {
        self.calls.lock().unwrap().push(what);
    }

    fn pod_config(&self, token: &str) -> anyhow::Result<JobConfig> {
        let addr = (*self.server.lock().unwrap()).ok_or_else(|| anyhow::anyhow!("no server"))?;
        Ok(JobConfig {
            connect_url: format!("ws://{addr}/runner/connect").parse()?,
            token: switchyard::secret::Secret::for_tests(token),
            exec: CommandConfig {
                workdir: PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
                    .join(format!("sy-pod-{}", Uuid::new_v4())),
                grace: Duration::from_millis(300),
                shim: Some(PathBuf::from(env!("CARGO_BIN_EXE_switchyard"))),
                ..CommandConfig::default()
            },
            claude: switchyard::agent::runtime::ClaudeConfig {
                program: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures/fake_claude/claude"),
                server: format!("http://{addr}").parse()?,
                config_dir: None,
                passthrough: Default::default(),
            },
        })
    }
}

fn labels_match(body: &Value, selector: &str) -> bool {
    selector.split(',').all(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        body["metadata"]["labels"][k].as_str() == Some(v)
    })
}

#[async_trait::async_trait]
impl K8sApi for FakeK8s {
    async fn create_job(&self, job: &Value) -> Result<JobRef, K8sError> {
        let name = job["metadata"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        self.record(format!("create_job {name}"));
        if let Some(e) = self.knobs.lock().unwrap().fail_create.clone() {
            return Err(e);
        }
        let fake = FakeJob {
            body: job.clone(),
            secret: None,
            pod: None,
        };
        self.jobs.lock().unwrap().insert(name.clone(), fake);
        self.created.lock().unwrap().push(job.clone());
        Ok(JobRef {
            name,
            uid: Uuid::new_v4().to_string(),
        })
    }

    async fn create_secret(&self, secret: &Value) -> Result<(), K8sError> {
        let owner = secret["metadata"]["ownerReferences"][0]["name"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        self.record(format!("create_secret {owner}"));
        let token = secret["stringData"]["token"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let knobs = self.knobs.lock().unwrap().clone();
        let pod = if knobs.never_starts.is_some() {
            None
        } else {
            let cfg = self
                .pod_config(&token)
                .map_err(|e| K8sError::Io(e.to_string()))?;
            let task = tokio::spawn(async move {
                if let Err(e) = run(cfg, std::future::pending()).await {
                    tracing::info!(error = %format!("{e:#}"), "fake pod: the runner ended");
                }
            });
            let handle = task.abort_handle();
            if let Some(after) = knobs.pod_dies_after {
                let h = handle.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(after).await;
                    h.abort();
                });
            }
            Some(handle)
        };
        self.tokens.lock().unwrap().push(token);
        self.secrets.lock().unwrap().push(secret.clone());
        if let Some(job) = self.jobs.lock().unwrap().get_mut(&owner) {
            job.secret = Some(secret.clone());
            job.pod = pod;
        }
        Ok(())
    }

    async fn delete_job(&self, name: &str) -> Result<(), K8sError> {
        self.record(format!("delete_job {name}"));
        if let Some(job) = self.jobs.lock().unwrap().remove(name)
            && let Some(pod) = job.pod
        {
            pod.abort();
        }
        Ok(())
    }

    async fn list_jobs(&self, label_selector: &str) -> Result<Vec<JobInfo>, K8sError> {
        self.record("list_jobs".into());
        Ok(self
            .jobs
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, j)| labels_match(&j.body, label_selector))
            .map(|(name, j)| JobInfo {
                name: name.clone(),
                lease: j.body["metadata"]["labels"][LEASE_LABEL]
                    .as_str()
                    .and_then(|l| l.parse().ok()),
            })
            .collect())
    }

    async fn job_pods(&self, job: &str) -> Result<Vec<PodState>, K8sError> {
        self.record(format!("job_pods {job}"));
        let knobs = self.knobs.lock().unwrap().clone();
        Ok(vec![match knobs.never_starts {
            Some(r) => PodState {
                phase: "Pending".into(),
                waiting_reason: Some(if r.is_empty() {
                    "ContainerCreating".into()
                } else {
                    r
                }),
                terminated_reason: None,
            },
            None => PodState {
                phase: "Running".into(),
                ..PodState::default()
            },
        }])
    }
}
