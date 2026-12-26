//! The k8s pool against a real cluster (roadmap Fáze 9; Rozhodnutí 9: manual, `make test-kind`,
//! never in CI — hence `#[ignore]`). `tests/kind/run.sh` sets `SY_K8S_*` (the API, the server's
//! ServiceAccount token, the namespace, the runner image loaded into kind) and `SY_KIND_BIND`
//! (the docker gateway the pods reach the test server at). Proves what the fake cannot: the
//! static runner runs in a foreign image (`busybox`) under Pod Security `restricted` with the
//! example RBAC and NetworkPolicy, a Stop deletes the Job, a missing image fails the start, and
//! nothing stays behind (the script checks Jobs and Secrets after).

use crate::command_support;
use crate::k8s_support;

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use serde_json::json;

use switchyard::k8s::K8sConfig;
use switchyard::k8s::api::K8sApi;
use switchyard::k8s::rest::RestK8s;
use switchyard::model::{Access, CommandDef, EndpointItem, Scope};

use crate::common::versions;
use crate::nested_support::{World, endpoint};
use k8s_support::boxed;

struct Kind {
    w: World,
    api: Arc<RestK8s>,
    pool: uuid::Uuid,
    token: String,
}

async fn kind(cmds: Vec<CommandDef>) -> Result<Kind> {
    let mut cfg = K8sConfig::from_lookup(&|k: &str| std::env::var(k).ok())?
        .context("SY_K8S_NAMESPACE is unset: run this through `make test-kind`")?;
    cfg.start_timeout = Duration::from_secs(120);
    let bind = std::env::var("SY_KIND_BIND").context("SY_KIND_BIND")?;
    let api = Arc::new(RestK8s::new(&cfg)?);
    let (mut w, _) = command_support::world_runner(None, &[]).await?;
    let (pool, _) = k8s_support::serve_api(&mut w, cfg, api.clone(), &bind).await?;
    let items = cmds
        .iter()
        .map(|c| EndpointItem::Command(c.slug.clone()))
        .collect();
    let mut ep = endpoint(Scope::Space, "boxes", items);
    ep.write_ceiling = Access::Write;
    let mut defs: Vec<_> = cmds.iter().map(versions::command).collect();
    defs.push(versions::endpoint(&ep));
    versions::put(&w.stores, w.admin_id, defs).await?;
    let (_, token) = w.user_token(&["member", "endpoint.boxes.call"]).await?;
    Ok(Kind {
        w,
        api,
        pool,
        token,
    })
}

async fn no_jobs_left(k: &Kind) -> bool {
    let selector = switchyard::k8s::spec::pool_selector(k.pool);
    for _ in 0..60 {
        if k.api.list_jobs(&selector).await.is_ok_and(|j| j.is_empty()) {
            return true;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    false
}

#[tokio::test]
#[ignore = "needs a kind cluster: make test-kind"]
async fn a_busybox_command_runs_in_a_restricted_job() -> Result<()> {
    let hello = boxed(
        "hello",
        &[
            "echo \"in $(uname -s) as $(id -u)\"",
            "echo '\"hi\"' > \"$SY_RESULT\"",
        ],
    );
    let k = kind(vec![hello]).await?;
    let (status, body) =
        command_support::test_run(&k.w, &k.w.admin_cookie, "hello", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    assert_eq!(body["value"], json!("hi"));
    assert!(body.to_string().contains("in Linux as 10001"), "{body:?}");
    assert!(no_jobs_left(&k).await, "the Job is deleted");
    k.w.db.teardown().await
}

#[tokio::test]
#[ignore = "needs a kind cluster: make test-kind"]
async fn a_stop_deletes_the_job() -> Result<()> {
    let k = kind(vec![boxed("nap", &["sleep 600"])]).await?;
    let (status, body) =
        k.w.json(
            Method::POST,
            "/api/v1/boxes/nap?wait=0",
            Some(&k.token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    let run_id = body["run_id"].as_str().unwrap_or_default().to_owned();
    // Running: the pod connected and started the process.
    let mut running = false;
    for _ in 0..120 {
        let (_, run) =
            k.w.json(
                Method::GET,
                &format!("/api/v1/runs/{run_id}"),
                Some(&k.token),
                None,
                None,
            )
            .await;
        if run["status"] == json!("running") {
            running = true;
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert!(running, "the Job's pod never started the process");
    let (status, _) =
        k.w.json(
            Method::POST,
            &format!("/api/v1/runs/{run_id}/cancel"),
            Some(&k.token),
            None,
            None,
        )
        .await;
    assert!(status.is_success());
    let done = command_support::wait_run(&k.w, &k.token, &run_id, Duration::from_secs(30)).await;
    assert_eq!(done["status"], json!("cancelled"), "{done:?}");
    assert!(no_jobs_left(&k).await, "the Job is deleted");
    k.w.db.teardown().await
}

#[tokio::test]
#[ignore = "needs a kind cluster: make test-kind"]
async fn a_missing_image_fails_the_start() -> Result<()> {
    let mut missing = boxed("missing", &["true"]);
    missing.runner.image = Some("switchyard-test/nonexistent:0".into());
    let k = kind(vec![missing]).await?;
    let (_, body) = command_support::test_run(&k.w, &k.w.admin_cookie, "missing", json!({})).await;
    assert_eq!(body["status"], json!("failed"), "{body:?}");
    let error = body["error"].as_str().unwrap_or_default();
    assert!(error.contains("k8s_start_failed"), "{body:?}");
    assert!(
        error.contains("ErrImagePull") || error.contains("ImagePullBackOff"),
        "{body:?}"
    );
    assert!(no_jobs_left(&k).await, "the Job is deleted");
    k.w.db.teardown().await
}
