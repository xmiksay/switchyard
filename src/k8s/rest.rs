//! [`RestK8s`]: [`K8sApi`] over the Kubernetes REST API with `reqwest` (roadmap Fáze 9) — five
//! calls and hand-written JSON instead of `kube`/`k8s-openapi`. TLS trusts the cluster's CA
//! (`SY_K8S_CA_FILE`) besides the public roots. The bearer token is **read from its file on every
//! request**: the kubelet rotates a projected ServiceAccount token in place. The API's address
//! is the operator's configuration, not a user's input, so the SSRF guard does not apply.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::Value;
use uuid::Uuid;

use super::K8sConfig;
use super::api::{JobInfo, JobRef, K8sApi, K8sError, LEASE_LABEL, PodState, pod_state};

/// The longest API error message kept (it reaches a run's error).
const MAX_MESSAGE: usize = 300;

pub struct RestK8s {
    client: reqwest::Client,
    base: String,
    namespace: String,
    token_file: PathBuf,
}

impl RestK8s {
    pub fn new(cfg: &K8sConfig) -> Result<Self> {
        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none());
        if cfg.ca_file.exists() {
            let pem = std::fs::read(&cfg.ca_file)
                .with_context(|| format!("reading {}", cfg.ca_file.display()))?;
            let ca = reqwest::Certificate::from_pem(&pem)
                .with_context(|| format!("{} is not a PEM certificate", cfg.ca_file.display()))?;
            builder = builder.add_root_certificate(ca);
        }
        Ok(Self {
            client: builder.build().context("building the k8s API client")?,
            base: cfg.api_url.trim_end_matches('/').to_owned(),
            namespace: cfg.namespace.clone(),
            token_file: cfg.token_file.clone(),
        })
    }

    fn jobs(&self) -> String {
        format!(
            "{}/apis/batch/v1/namespaces/{}/jobs",
            self.base, self.namespace
        )
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<Value, K8sError> {
        let token = tokio::fs::read_to_string(&self.token_file)
            .await
            .map_err(|e| K8sError::Io(format!("reading the API token: {e}")))?;
        let resp = req
            .bearer_auth(token.trim())
            .send()
            .await
            .map_err(|e| K8sError::Io(format!("calling the k8s API: {e}")))?;
        let status = resp.status().as_u16();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if (200..300).contains(&status) {
            return Ok(body);
        }
        let mut message = body["message"].as_str().unwrap_or_default().to_owned();
        message.truncate(message.floor_char_boundary(MAX_MESSAGE));
        Err(match status {
            403 => K8sError::Forbidden(message),
            404 => K8sError::NotFound,
            409 => K8sError::Conflict(message),
            _ => K8sError::Api { status, message },
        })
    }
}

#[async_trait::async_trait]
impl K8sApi for RestK8s {
    async fn create_job(&self, job: &Value) -> Result<JobRef, K8sError> {
        let body = self.send(self.client.post(self.jobs()).json(job)).await?;
        let meta = &body["metadata"];
        match (meta["name"].as_str(), meta["uid"].as_str()) {
            (Some(name), Some(uid)) => Ok(JobRef {
                name: name.to_owned(),
                uid: uid.to_owned(),
            }),
            _ => Err(K8sError::Api {
                status: 201,
                message: "the created Job has no name or uid".into(),
            }),
        }
    }

    async fn create_secret(&self, secret: &Value) -> Result<(), K8sError> {
        let url = format!("{}/api/v1/namespaces/{}/secrets", self.base, self.namespace);
        self.send(self.client.post(url).json(secret)).await?;
        Ok(())
    }

    async fn delete_job(&self, name: &str) -> Result<(), K8sError> {
        let url = format!("{}/{name}", self.jobs());
        let req = self
            .client
            .delete(url)
            .query(&[("propagationPolicy", "Background")]);
        match self.send(req).await {
            Ok(_) | Err(K8sError::NotFound) => Ok(()),
            Err(e) => Err(e),
        }
    }

    async fn list_jobs(&self, label_selector: &str) -> Result<Vec<JobInfo>, K8sError> {
        let req = self
            .client
            .get(self.jobs())
            .query(&[("labelSelector", label_selector)]);
        let body = self.send(req).await?;
        Ok(items(&body)
            .filter_map(|j| {
                let meta = &j["metadata"];
                Some(JobInfo {
                    name: meta["name"].as_str()?.to_owned(),
                    lease: meta["labels"][LEASE_LABEL]
                        .as_str()
                        .and_then(|l| l.parse::<Uuid>().ok()),
                })
            })
            .collect())
    }

    async fn job_pods(&self, job: &str) -> Result<Vec<PodState>, K8sError> {
        let url = format!("{}/api/v1/namespaces/{}/pods", self.base, self.namespace);
        let selector = format!("job-name={job}");
        let req = self.client.get(url).query(&[("labelSelector", selector)]);
        let body = self.send(req).await?;
        Ok(items(&body).map(pod_state).collect())
    }
}

fn items(list: &Value) -> impl Iterator<Item = &Value> {
    list["items"].as_array().into_iter().flatten()
}
