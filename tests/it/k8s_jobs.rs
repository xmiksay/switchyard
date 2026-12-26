//! The k8s pool end to end over `FakeK8s` (roadmap Fáze 9): a command with an image runs in a
//! Job (the pool's run, masked as on a daemon, the Job named on the run, its token neither stored
//! nor reused, the Job and its token gone after), a job without an image never goes to the pool,
//! the pool's capacity queues, and a start that cannot succeed fails at once with its reason.

use crate::command_support;
use crate::k8s_support;

use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::json;

use switchyard::k8s::api::K8sError;

use command_support::{TOKEN, all_run_text, echo_tok, echo_tok_value, test_run};
use k8s_support::{Knobs, boxed, eventually};

#[tokio::test]
async fn a_command_with_an_image_runs_in_a_job_that_goes_after() -> Result<()> {
    let mut cmd = echo_tok();
    cmd.slug = "boxed-tok".parse()?;
    cmd.runner.labels.clear();
    cmd.runner.image = Some("busybox:1.36".into());
    let k = k8s_support::world(2, Knobs::default(), vec![cmd]).await?;
    let (status, body) = test_run(&k.w, &k.w.admin_cookie, "boxed-tok", json!({"msg": "hi"})).await;
    assert_eq!(status.as_u16(), 200, "{body:?}");
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    assert_eq!(body["value"], echo_tok_value("hi"), "masked as on a daemon");
    let runner = &body["exec"]["runner"];
    assert_eq!(runner["id"], json!(k.pool.to_string()), "{body:?}");
    assert_eq!(runner["name"], json!("k8s"));
    let job = runner["job"]
        .as_str()
        .context("the Job is named")?
        .to_owned();
    assert!(job.starts_with("sy-") && job.len() == 35, "{job}");

    let secrets = k.fake.secrets.lock().unwrap().clone();
    assert_eq!(secrets.len(), 1);
    let owner = &secrets[0]["metadata"]["ownerReferences"][0];
    assert_eq!(owner["kind"], json!("Job"));
    assert_eq!(owner["name"], json!(job));
    let calls: Vec<String> = k
        .fake
        .calls()
        .into_iter()
        .filter(|c| c != "list_jobs")
        .collect();
    assert_eq!(
        calls[..2],
        [format!("create_job {job}"), format!("create_secret {job}")]
    );
    assert!(
        eventually(Duration::from_secs(5), || k.fake.job_names().is_empty()).await,
        "the Job is deleted after its run: {:?}",
        k.fake.calls()
    );
    assert!(k.fake.calls().contains(&format!("delete_job {job}")));

    // The token is in no table, and spent: it never connects again.
    let token = k.fake.tokens.lock().unwrap()[0].clone();
    let text = all_run_text(&k.w).await?;
    assert!(!text.contains(&token) && !text.contains(TOKEN));
    assert_eq!(
        command_support::raw::refused_status(k.addr, &token).await,
        Some(401)
    );
    k.w.db.teardown().await
}

#[tokio::test]
async fn a_job_without_an_image_never_goes_to_the_pool() -> Result<()> {
    let mut plain = command_support::command("plain", &["true"], Vec::new());
    plain.runner.labels.clear();
    plain.queue_ttl = Duration::from_secs(1);
    let k = k8s_support::world(2, Knobs::default(), vec![plain]).await?;
    let (_, body) = test_run(&k.w, &k.w.admin_cookie, "plain", json!({})).await;
    assert_eq!(body["status"], json!("expired"), "{body:?}");
    assert!(k.fake.calls().iter().all(|c| !c.starts_with("create_job")));
    k.w.db.teardown().await
}

#[tokio::test]
async fn the_pools_capacity_queues_jobs() -> Result<()> {
    let mut nap = boxed("nap", &["sleep 2"]);
    nap.queue_ttl = Duration::from_secs(1);
    let k = k8s_support::world(1, Knobs::default(), vec![nap]).await?;
    let first = k8s_support::start(&k, "nap", json!({})).await;
    assert!(
        eventually(Duration::from_secs(5), || k.fake.job_names().len() == 1).await,
        "the first run got the slot"
    );
    let second = k8s_support::start(&k, "nap", json!({})).await;
    let second = k8s_support::ended(&k, &second).await;
    assert_eq!(second["status"], json!("expired"), "{second:?}");
    let first = k8s_support::ended(&k, &first).await;
    assert_eq!(first["status"], json!("succeeded"), "{first:?}");
    k.w.db.teardown().await
}

#[tokio::test]
async fn a_start_that_cannot_succeed_fails_with_its_reason() -> Result<()> {
    let knobs = Knobs {
        never_starts: Some("ImagePullBackOff".into()),
        ..Knobs::default()
    };
    let k = k8s_support::world(1, knobs, vec![boxed("pull", &["true"])]).await?;
    let started = std::time::Instant::now();
    let (_, body) = test_run(&k.w, &k.w.admin_cookie, "pull", json!({})).await;
    assert_eq!(body["status"], json!("failed"), "{body:?}");
    assert_eq!(body["exec"]["error_kind"], json!("spawn_failed"));
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("k8s_start_failed: ImagePullBackOff"),
        "{body:?}"
    );
    assert!(
        started.elapsed() < k8s_support::START_TIMEOUT,
        "at once, not at the timeout"
    );
    assert!(eventually(Duration::from_secs(5), || k.fake.job_names().is_empty()).await);

    // Waiting with no fatal reason: the start timeout, naming what it waited for.
    k.fake.set_knobs(Knobs {
        never_starts: Some(String::new()),
        ..Knobs::default()
    });
    let (_, body) = test_run(&k.w, &k.w.admin_cookie, "pull", json!({})).await;
    let error = body["error"].as_str().unwrap_or_default();
    assert!(error.contains("k8s_start_timeout"), "{body:?}");
    assert!(error.contains("ContainerCreating"), "{body:?}");

    // RBAC refusing the Job says so.
    k.fake.set_knobs(Knobs {
        fail_create: Some(K8sError::Forbidden("jobs.batch is forbidden".into())),
        ..Knobs::default()
    });
    let (_, body) = test_run(&k.w, &k.w.admin_cookie, "pull", json!({})).await;
    let error = body["error"].as_str().unwrap_or_default();
    assert!(
        error.contains("RBAC") && error.contains("sy-test"),
        "{body:?}"
    );
    assert!(eventually(Duration::from_secs(5), || k.fake.job_names().is_empty()).await);
    k.w.db.teardown().await
}
