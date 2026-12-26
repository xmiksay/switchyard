//! Replay past retention (Fáze H): a hook without a signed timestamp keeps each finished
//! delivery's body fingerprint in `hook_seen_bodies` when retention purges the delivery, so a
//! captured body re-sent later is still a duplicate. A hook with a signed timestamp keeps none
//! (its window refuses an old replay), and rotating the secret forgets them.

use crate::trigger_support;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::json;

use switchyard::server::triggers::dispatcher::drain;
use switchyard::store::DeliveryStore;
use trigger_support::{SECRET, TWorld, world};

async fn seen(w: &TWorld) -> Result<i64> {
    w.db.conn
        .query_one(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT count(*) AS n FROM hook_seen_bodies",
        ))
        .await?
        .context("a count row")?
        .try_get::<i64>("", "n")
        .context("n")
}

/// Retention as if its window had passed for everything received so far.
async fn purge_all(w: &TWorld) -> Result<u64> {
    let tomorrow = chrono::Utc::now() + chrono::Duration::days(1);
    Ok(DeliveryStore::new(w.db.conn.clone())
        .purge(tomorrow)
        .await?)
}

#[tokio::test]
async fn a_purged_body_is_still_a_duplicate() -> Result<()> {
    let w = world().await?;
    w.space_hook("gh", "echo", json!({})).await;
    let (first, _) = w.deliver_signed("gh", "d-1", json!({"n": 1})).await;
    assert_eq!(first, StatusCode::ACCEPTED);
    assert_eq!(drain(&w.state).await, 1);
    assert_eq!(purge_all(&w).await?, 1);
    assert!(w.deliveries("gh").await.is_empty());
    assert_eq!(seen(&w).await?, 1);

    let (again, body) = w.deliver_signed("gh", "d-2", json!({"n": 1})).await;
    assert_eq!(again, StatusCode::OK);
    assert_eq!(body["status"], "duplicate");
    let (other, _) = w.deliver_signed("gh", "d-3", json!({"n": 2})).await;
    assert_eq!(other, StatusCode::ACCEPTED);
    w.0.db.teardown().await
}

#[tokio::test]
async fn rotating_the_secret_forgets_the_bodies() -> Result<()> {
    let w = world().await?;
    w.space_hook("gh", "echo", json!({})).await;
    w.deliver_signed("gh", "d-1", json!({"n": 1})).await;
    drain(&w.state).await;
    purge_all(&w).await?;
    assert_eq!(seen(&w).await?, 1);

    let (status, _) = w
        .json(
            Method::PUT,
            "/api/hooks/gh/secret",
            None,
            Some(&w.admin_cookie),
            Some(json!({"secret": SECRET})),
        )
        .await;
    assert!(status.is_success(), "{status}");
    assert_eq!(seen(&w).await?, 0);
    let (again, _) = w.deliver_signed("gh", "d-2", json!({"n": 1})).await;
    assert_eq!(again, StatusCode::ACCEPTED);
    w.0.db.teardown().await
}

#[tokio::test]
async fn a_signed_timestamp_hook_keeps_no_fingerprint() -> Result<()> {
    let w = world().await?;
    let verify = json!({
        "preset": "hmac", "header": "x-sig", "algorithm": "sha256", "encoding": "hex",
        "prefix": "v0=", "delivery_header": "x-id",
        "timestamp": {"header": "x-ts", "window_secs": 300, "signed": "v0:{timestamp}:{body}"}
    });
    w.space_hook("ts", "echo", json!({"verify": verify})).await;
    let body = b"payload=1".to_vec();
    let ts = chrono::Utc::now().timestamp().to_string();
    let mut signed = format!("v0:{ts}:").into_bytes();
    signed.extend_from_slice(&body);
    let sig = format!(
        "v0={}",
        switchyard::trigger::verify::sign_hex_sha256(SECRET.as_bytes(), &signed)
    );
    let (status, _, _) = w
        .deliver(
            "ts",
            &[("x-sig", &sig), ("x-ts", &ts), ("x-id", "t-1")],
            None,
            body,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    drain(&w.state).await;
    assert_eq!(purge_all(&w).await?, 1);
    assert_eq!(seen(&w).await?, 0);
    w.0.db.teardown().await
}
