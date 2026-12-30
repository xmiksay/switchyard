//! The k8s pool as a runner (roadmap Fáze 9, Rozhodnutí 9): listed as `kind: k8s`, never renamed
//! or relabelled, its name no daemon's; revoking it interrupts its runs (`runner_revoked`) and
//! deletes their Jobs, deleting it lets the next start make it again; reconcile deletes only the
//! pool's own Jobs that no lease holds.

use crate::k8s_support;

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::json;
use uuid::Uuid;

use switchyard::k8s::pool::Pool;

use k8s_support::{K8sWorld, Knobs, boxed, eventually};

async fn admin(
    k: &K8sWorld,
    method: Method,
    path: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    k.w.json(method, path, None, Some(&k.w.admin_cookie), body)
        .await
}

#[tokio::test]
async fn the_pool_is_listed_kept_and_revoked_like_a_runner() -> Result<()> {
    let k = k8s_support::world(1, Knobs::default(), vec![boxed("nap", &["sleep 30"])]).await?;
    let (_, list) = admin(&k, Method::GET, "/api/runners?scope=space", None).await;
    let pool = list["items"]
        .as_array()
        .and_then(|l| l.iter().find(|r| r["kind"] == json!("k8s")))
        .cloned()
        .unwrap_or_default();
    assert_eq!(pool["id"], json!(k.pool.to_string()), "{list:?}");
    assert_eq!(pool["online"], json!(true));
    let path = format!("/api/runners/{}", k.pool);
    let (status, body) = admin(
        &k,
        Method::PUT,
        &path,
        Some(json!({"name": "other", "labels": []})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body:?}");
    let (status, body) = admin(
        &k,
        Method::POST,
        "/api/runners",
        Some(json!({"name": "k8s", "scope": "space", "labels": []})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body:?}");

    let run_id = k8s_support::start(&k, "nap", json!({})).await;
    assert!(
        eventually(Duration::from_secs(5), || k.w.state.hub.status(k.pool).1
            == 1)
        .await
    );
    let (status, _) = admin(&k, Method::POST, &format!("{path}/revoke"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let done = k8s_support::ended(&k, &run_id).await;
    assert_eq!(done["status"], json!("interrupted"), "{done:?}");
    assert!(
        eventually(Duration::from_secs(5), || k.fake.job_names().is_empty()).await,
        "{:?}",
        k.fake.calls()
    );
    assert!(
        !k.w.state.hub.status(k.pool).0,
        "the pool is out of the hub"
    );
    assert!(
        switchyard::k8s::pool::attach(&k.w.state).await.is_none(),
        "revoked stays off"
    );

    // Deleted, the next start makes it again.
    let (status, _) = admin(&k, Method::DELETE, &path, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let again = switchyard::k8s::pool::attach(&k.w.state).await;
    assert!(again.is_some(), "a new pool row is attached");
    let id = k.w.state.k8s.as_ref().and_then(|k| k.pool_id());
    assert!(id.is_some_and(|id| id != k.pool));
    k.w.db.teardown().await
}

#[tokio::test]
async fn reconcile_deletes_only_the_pools_own_orphans() -> Result<()> {
    let k = k8s_support::world(1, Knobs::default(), vec![boxed("nap", &["sleep 30"])]).await?;
    let run_id = k8s_support::start(&k, "nap", json!({})).await;
    assert!(eventually(Duration::from_secs(5), || k.fake.job_names().len() == 1).await);
    let live = k.fake.job_names()[0].clone();
    let labels = |pool: Uuid| {
        json!({
            "app.kubernetes.io/managed-by": "switchyard",
            "switchyard.io/pool": pool.to_string(),
            "switchyard.io/lease": Uuid::new_v4().to_string(),
        })
    };
    k.fake.leave("sy-orphan", labels(k.pool));
    k.fake.leave("sy-foreign", labels(Uuid::new_v4()));
    let state = &k.w.state;
    let pool = Pool {
        k8s: state.k8s.clone().ok_or_else(|| anyhow::anyhow!("k8s"))?,
        hub: Arc::clone(&state.hub),
        runs: state.stores().run(),
        id: k.pool,
        lease_ttl: state.cfg.runners.lease_ttl,
        server_url: state.cfg.base_url.clone(),
    };
    assert_eq!(switchyard::k8s::reconcile::once(&pool).await, 1);
    let mut left = k.fake.job_names();
    left.sort();
    let mut want = vec![live, "sy-foreign".to_owned()];
    want.sort();
    assert_eq!(left, want);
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
    k.w.db.teardown().await
}
