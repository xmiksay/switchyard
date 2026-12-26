//! How a k8s Job's run ends (roadmap Fáze 9): a Stop cancels it, kills its process and deletes
//! its Job; a pod that dies ends its run `interrupted` (`runner_lost`) at once.

use crate::k8s_support;

use std::time::Duration;

use anyhow::Result;
use axum::http::Method;
use serde_json::json;

use k8s_support::{Knobs, boxed, eventually};

/// Whether any process's command line holds `marker`.
pub fn process_alive(marker: &str) -> bool {
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read(e.path().join("cmdline")).ok())
        .any(|c| String::from_utf8_lossy(&c).contains(marker))
}

pub fn marker() -> String {
    format!("29.{}", uuid::Uuid::new_v4().as_u128() % 1_000_000_000)
}

#[tokio::test]
async fn a_stopped_job_is_cancelled_killed_and_deleted() -> Result<()> {
    let marker = marker();
    let nap = boxed("nap", &[&format!("sleep {marker}")]);
    let k = k8s_support::world(1, Knobs::default(), vec![nap]).await?;
    let run_id = k8s_support::start(&k, "nap", json!({})).await;
    assert!(
        eventually(Duration::from_secs(5), || process_alive(&marker)).await,
        "the job started"
    );
    let (status, body) =
        k.w.json(
            Method::POST,
            &format!("/api/v1/runs/{run_id}/cancel"),
            Some(&k.token),
            None,
            None,
        )
        .await;
    assert!(status.is_success(), "{status} {body:?}");
    let done = k8s_support::ended(&k, &run_id).await;
    assert_eq!(done["status"], json!("cancelled"), "{done:?}");
    assert!(eventually(Duration::from_secs(5), || k.fake.job_names().is_empty()).await);
    assert!(
        eventually(Duration::from_secs(5), || !process_alive(&marker)).await,
        "the process outlived its Job"
    );
    k.w.db.teardown().await
}

#[tokio::test]
async fn a_dead_pod_interrupts_its_run_at_once() -> Result<()> {
    let marker = marker();
    let knobs = Knobs {
        pod_dies_after: Some(Duration::from_millis(800)),
        ..Knobs::default()
    };
    let nap = boxed("nap", &[&format!("sleep {marker}")]);
    let k = k8s_support::world(1, knobs, vec![nap]).await?;
    let run_id = k8s_support::start(&k, "nap", json!({})).await;
    let done = k8s_support::ended(&k, &run_id).await;
    assert_eq!(done["status"], json!("interrupted"), "{done:?}");
    let (_, run) =
        k.w.json(
            Method::GET,
            &format!("/api/runs/{run_id}"),
            None,
            Some(&k.w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(run["exec"]["error_kind"], json!("runner_lost"), "{run:?}");
    assert!(eventually(Duration::from_secs(5), || k.fake.job_names().is_empty()).await);
    assert!(eventually(Duration::from_secs(5), || !process_alive(&marker)).await);
    k.w.db.teardown().await
}
