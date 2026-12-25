//! Rozhodnutí 3/O5: a hook whose signature covers no timestamp dedupes on `sha256(body)` as well
//! as on its (unsigned) delivery id; a hook with a signed timestamp dedupes on the id only.
//! Redelivery reuses the stored delivery and never meets the intake dedupe.

mod common;
mod fixture;
mod nested_support;
mod trigger_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::json;

use switchyard::server::triggers::dispatcher::drain;
use switchyard::trigger::verify::sign_hex_sha256;
use trigger_support::{SECRET, world};

#[tokio::test]
async fn an_unsigned_id_does_not_make_the_same_body_new() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    w.space_hook("gh", "echo", json!({})).await;
    let (first, _) = w.deliver_signed("gh", "d-1", json!({"n": 1})).await;
    assert_eq!(first, StatusCode::ACCEPTED);
    let (again, body) = w.deliver_signed("gh", "d-2", json!({"n": 1})).await;
    assert_eq!(again, StatusCode::OK);
    assert_eq!(body["status"], "duplicate");
    let (other, _) = w.deliver_signed("gh", "d-3", json!({"n": 2})).await;
    assert_eq!(other, StatusCode::ACCEPTED);
    assert_eq!(w.deliveries("gh").await.len(), 2);
    assert_eq!(drain(&w.state).await, 2);

    // Redelivery requeues the stored delivery: no intake dedupe in the way, no new row.
    let stored = w
        .deliveries("gh")
        .await
        .into_iter()
        .find(|d| d.delivery_id == "d-1")
        .expect("d-1");
    assert_eq!(stored.status, "succeeded", "{:?}", stored.error);
    let (status, _) = w
        .json(
            Method::POST,
            &format!("/api/hooks/gh/deliveries/{}/redeliver", stored.id),
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(drain(&w.state).await, 1);
    assert_eq!(w.deliveries("gh").await.len(), 2);
    Ok(())
}

#[tokio::test]
async fn a_token_hook_dedupes_on_the_body_too() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    let verify = json!({"preset": "token", "header": "x-token", "delivery_header": "x-id"});
    w.space_hook("tok", "echo", json!({"verify": verify})).await;
    let send = |id: &'static str, body: &'static [u8]| {
        let w = &w;
        async move {
            w.deliver(
                "tok",
                &[("x-token", SECRET), ("x-id", id)],
                None,
                body.to_vec(),
            )
            .await
            .0
        }
    };
    assert_eq!(send("a", b"same").await, StatusCode::ACCEPTED);
    assert_eq!(send("b", b"same").await, StatusCode::OK);
    assert_eq!(send("c", b"different").await, StatusCode::ACCEPTED);
    Ok(())
}

#[tokio::test]
async fn concurrent_resends_of_one_body_store_it_once() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    w.space_hook("gh", "echo", json!({})).await;
    let body = json!({"race": true});
    let (a, b) = tokio::join!(
        w.deliver_signed("gh", "r-1", body.clone()),
        w.deliver_signed("gh", "r-2", body),
    );
    let mut got = [a.0, b.0];
    got.sort();
    assert_eq!(got, [StatusCode::OK, StatusCode::ACCEPTED]);
    assert_eq!(w.deliveries("gh").await.len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_signed_timestamp_hook_takes_the_same_body_under_a_new_id() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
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
    let sig = format!("v0={}", sign_hex_sha256(SECRET.as_bytes(), &signed));
    let mut statuses = Vec::new();
    for id in ["t-1", "t-2", "t-2"] {
        let (status, _, _) = w
            .deliver(
                "ts",
                &[("x-sig", &sig), ("x-ts", &ts), ("x-id", id)],
                None,
                body.clone(),
            )
            .await;
        statuses.push(status);
    }
    // Same body, new id: accepted; the id itself still dedupes.
    assert_eq!(
        statuses,
        [StatusCode::ACCEPTED, StatusCode::ACCEPTED, StatusCode::OK]
    );
    assert!(
        w.deliveries("ts")
            .await
            .iter()
            .all(|d| d.status == "pending")
    );
    Ok(())
}
