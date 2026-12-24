//! T7: an approved space authorization's credential and expiry change at once — but only when
//! the accompanying proposal is accepted; a refused update leaves the live row untouched.
//! A never-approved draft keeps its sealed credential across edits. Skipped without
//! `TEST_DATABASE_URL`.

mod api_support;
mod common;
mod fixture;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::json;

use api_support::{admin, approve_all, setup};

#[tokio::test]
async fn a_refused_authorization_update_keeps_the_live_credential() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    let (status, resp) = admin(
        &h,
        Method::POST,
        "/api/authorizations",
        Some(
            json!({"slug": "tok", "scope": "space", "kind": "token", "credential": "old",
                    "expires_at": "2030-01-01T00:00:00Z"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{resp:?}");
    approve_all(&h).await;

    // The proposal is refused (no such external app): neither credential nor expiry moves.
    let (status, resp) = admin(
        &h,
        Method::PUT,
        "/api/authorizations/tok",
        Some(
            json!({"kind": "app", "app": "no-such-app", "credential": "new",
                    "expires_at": "2031-01-01T00:00:00Z"}),
        ),
    )
    .await;
    assert!(status.is_client_error(), "{status}: {resp:?}");
    let (status, view) = admin(&h, Method::GET, "/api/authorizations/tok", None).await;
    assert_eq!(status, StatusCode::OK, "{view:?}");
    assert_eq!(
        view["expires_at"],
        json!("2030-01-01T00:00:00Z"),
        "{view:?}"
    );
    assert!(view["pending"].is_null(), "no draft either: {view:?}");

    // An accepted update does change it at once.
    let (status, resp) = admin(
        &h,
        Method::PUT,
        "/api/authorizations/tok",
        Some(json!({"kind": "token", "credential": "new",
                    "expires_at": "2031-01-01T00:00:00Z"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp:?}");
    assert_eq!(
        resp["expires_at"],
        json!("2031-01-01T00:00:00Z"),
        "{resp:?}"
    );
    h.db.teardown().await
}

#[tokio::test]
async fn editing_a_draft_authorization_keeps_its_credential_and_can_clear_its_expiry() -> Result<()>
{
    let Some(h) = setup().await? else {
        return Ok(());
    };
    let (status, resp) = admin(
        &h,
        Method::POST,
        "/api/authorizations",
        Some(json!({"slug": "tok", "scope": "space", "kind": "token", "credential": "secret"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{resp:?}");
    assert_eq!(resp["has_credential"], json!(true), "{resp:?}");

    // The form leaves the credential "unchanged" (absent) and sets an expiry.
    let (status, view) = admin(
        &h,
        Method::PUT,
        "/api/authorizations/tok",
        Some(json!({"kind": "token", "expires_at": "2030-01-01T00:00:00Z"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view:?}");
    assert_eq!(view["has_credential"], json!(true), "{view:?}");
    assert_eq!(
        view["expires_at"],
        json!("2030-01-01T00:00:00Z"),
        "{view:?}"
    );

    // A PUT with neither clears the draft's expiry and still keeps the credential.
    let (status, view) = admin(
        &h,
        Method::PUT,
        "/api/authorizations/tok",
        Some(json!({"kind": "token"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view:?}");
    assert_eq!(view["has_credential"], json!(true), "{view:?}");
    assert!(view["expires_at"].is_null(), "{view:?}");

    approve_all(&h).await;
    let (status, view) = admin(&h, Method::GET, "/api/authorizations/tok", None).await;
    assert_eq!(status, StatusCode::OK, "{view:?}");
    assert!(view["pending"].is_null(), "approved: {view:?}");
    assert_eq!(view["has_credential"], json!(true), "live row: {view:?}");
    h.db.teardown().await
}
