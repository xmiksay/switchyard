//! Rozhodnutí 5/O2: a hook whose `verify` carries a `challenge` answers a **verified** URL
//! handshake (Slack's `url_verification`) with `200` and the challenge, storing nothing and
//! starting no run; an unverified one is `401` like any delivery.

mod common;
mod fixture;
mod nested_support;
mod trigger_support;

use anyhow::Result;
use axum::http::StatusCode;
use serde_json::json;

use trigger_support::{github, sign, world};

#[tokio::test]
async fn a_verified_handshake_is_answered_and_nothing_is_stored() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    let mut verify = github();
    verify["challenge"] = json!({"type": "url_verification", "pointer": "/challenge"});
    w.space_hook("slackish", "echo", json!({"verify": verify}))
        .await;

    let body = br#"{"type":"url_verification","challenge":"c-123"}"#.to_vec();
    let sig = sign(&body);
    let (status, value, headers) = w
        .deliver(
            "slackish",
            &[("x-hub-signature-256", &sig)],
            Some("application/json"),
            body.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    // Plain text, not JSON: the response body is the challenge itself.
    assert_eq!(value, serde_json::Value::Null);
    assert!(
        headers
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.starts_with("text/plain"))
    );
    assert!(w.deliveries("slackish").await.is_empty());

    // The same handshake with a wrong signature is refused before the challenge is looked at.
    let wrong = sign(b"something else");
    let (status, value, _) = w
        .deliver(
            "slackish",
            &[("x-hub-signature-256", &wrong)],
            Some("application/json"),
            body,
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(value, json!({"error": "invalid_signature"}));
    assert!(w.deliveries("slackish").await.is_empty());

    // Any other event type is an ordinary delivery.
    let (status, _) = w
        .deliver_signed("slackish", "d-1", json!({"type": "event_callback"}))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(w.deliveries("slackish").await.len(), 1);
    Ok(())
}

#[tokio::test]
async fn the_answer_is_the_challenge_text() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    let mut verify = github();
    verify["challenge"] = json!({"type": "url_verification", "pointer": "/challenge"});
    w.space_hook("slackish2", "echo", json!({"verify": verify}))
        .await;
    let body = br#"{"type":"url_verification","challenge":"plain-answer"}"#.to_vec();
    let sig = sign(&body);
    let text = w
        .deliver_text(
            "slackish2",
            &[("x-hub-signature-256", &sig)],
            Some("application/json"),
            body,
        )
        .await;
    assert_eq!(text, (StatusCode::OK, "plain-answer".to_owned()));
    Ok(())
}
