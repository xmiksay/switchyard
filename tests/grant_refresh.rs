//! Refreshing the permission snapshot from the session grant (roadmap 2a "obnova claimu z grantu
//! session", O2, O3): lazily on session use once the grant's access token has expired. Through
//! the real router against the mock IdP. Skipped without `TEST_DATABASE_URL`.

mod common;

#[path = "oidc_support/flow.rs"]
mod flow;
#[path = "oidc_support/idp.rs"]
mod idp;
#[path = "oidc_support/idp_grants.rs"]
mod idp_grants;
#[path = "oauth_support/wire.rs"]
mod wire;

use std::time::Duration;

use anyhow::Result;
use axum::Router;
use axum::http::StatusCode;
use chrono::Utc;
use sea_orm::sea_query::Expr;
use sea_orm::{ConnectionTrait, EntityTrait};
use serde_json::{Value, json};

use switchyard::entity::{grants, sessions, users};
use switchyard::server::build_router;

use common::ScratchDb;
use flow::login_as;
use idp::MockIdp;

/// Makes the next session use refresh the grant.
async fn expire_grants(conn: &impl ConnectionTrait) -> Result<()> {
    grants::Entity::update_many()
        .col_expr(
            grants::Column::AccessExpiresAt,
            Expr::value(Utc::now() - chrono::Duration::minutes(1)),
        )
        .exec(conn)
        .await?;
    Ok(())
}

async fn me(router: &Router, cookie: &str) -> (StatusCode, Value) {
    let (status, _, body) = wire::get(router, "/api/me", Some(cookie)).await;
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

async fn create_space_service(router: &Router, cookie: &str) -> StatusCode {
    let body = json!({
        "slug": "space-svc",
        "scope": "space",
        "base_url": "https://api.example.com",
        "origin_allowlist": ["https://api.example.com"],
        "timeout_ms": 1000,
        "max_concurrency": 1,
        "max_response_bytes": 1000
    });
    let req = axum::http::Request::builder()
        .method("POST")
        .uri("/api/services")
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .header(axum::http::header::COOKIE, cookie)
        .body(axum::body::Body::from(body.to_string()))
        .expect("valid request");
    wire::send(router, req).await.0
}

#[tokio::test]
async fn a_changed_claim_reaches_the_snapshot_on_the_next_refresh() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let idp = MockIdp::start().await;
    let router = build_router(flow::state(&idp, &db.conn)?);
    let cookie = login_as(&router, &idp, "alice", &["member", "admin"])
        .await
        .expect("login");
    assert_eq!(
        me(&router, &cookie).await.1["roles"],
        json!(["member", "admin"])
    );

    idp.set_perms(&["member"]);
    // Not expired yet: no refresh, the old snapshot holds.
    assert_eq!(
        me(&router, &cookie).await.1["roles"],
        json!(["member", "admin"])
    );
    assert_eq!(idp.refresh_calls(), 0);

    expire_grants(&db.conn).await?;
    let (status, body) = me(&router, &cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["roles"], json!(["member"]));
    assert_eq!(idp.refresh_calls(), 1);
    assert_eq!(
        create_space_service(&router, &cookie).await,
        StatusCode::FORBIDDEN,
        "no longer admin, so no space writes"
    );
    db.teardown().await
}

#[tokio::test]
async fn invalid_grant_ends_the_session_and_deletes_the_grant() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let idp = MockIdp::start().await;
    let router = build_router(flow::state(&idp, &db.conn)?);
    let cookie = login_as(&router, &idp, "bob", &["member"])
        .await
        .expect("login");

    idp.set_invalid_grant(true);
    expire_grants(&db.conn).await?;
    assert_eq!(me(&router, &cookie).await.0, StatusCode::UNAUTHORIZED);
    assert!(grants::Entity::find().one(&db.conn).await?.is_none());
    assert!(sessions::Entity::find().one(&db.conn).await?.is_none());
    db.teardown().await
}

/// A refresh token that no longer opens (kid rotated out of `SY_SECRET_KEYS`, row tampered with)
/// ends the session with a 401 rather than failing every request with a 500.
#[tokio::test]
async fn an_unreadable_refresh_token_ends_the_session() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let idp = MockIdp::start().await;
    let router = build_router(flow::state(&idp, &db.conn)?);
    let cookie = login_as(&router, &idp, "carol", &["member"])
        .await
        .expect("login");

    grants::Entity::update_many()
        .col_expr(
            grants::Column::RefreshToken,
            Expr::value(json!({"kid": "gone", "nonce": "AAAA", "ct": "AAAA"})),
        )
        .exec(&db.conn)
        .await?;
    expire_grants(&db.conn).await?;
    assert_eq!(me(&router, &cookie).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(idp.refresh_calls(), 0);
    assert!(grants::Entity::find().one(&db.conn).await?.is_none());
    assert!(sessions::Entity::find().one(&db.conn).await?.is_none());
    db.teardown().await
}

/// One `/token` call however many requests race — an IdP with refresh-token reuse detection
/// would otherwise revoke the whole family.
#[tokio::test]
async fn concurrent_requests_refresh_exactly_once() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let idp = MockIdp::start().await;
    let router = build_router(flow::state(&idp, &db.conn)?);
    let cookie = login_as(&router, &idp, "carol", &["member"])
        .await
        .expect("login");

    idp.set_refresh_delay(Some(Duration::from_millis(300)));
    expire_grants(&db.conn).await?;
    let calls = (0..5).map(|_| me(&router, &cookie));
    let results = futures::future::join_all(calls).await;
    for (status, _) in results {
        assert_eq!(status, StatusCode::OK);
    }
    assert_eq!(idp.refresh_calls(), 1);
    db.teardown().await
}

/// roadmap O2: a refresh without an ID token rotates the refresh token but leaves the snapshot —
/// and its TTL — alone; once the TTL is past, the session stops working.
#[tokio::test]
async fn without_an_id_token_the_snapshot_ages_until_the_ttl_ends_it() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let idp = MockIdp::start().await;
    let router = build_router(flow::state(&idp, &db.conn)?);
    let cookie = login_as(&router, &idp, "dave", &["member", "admin"])
        .await
        .expect("login");
    let before = users::Entity::find().one(&db.conn).await?.expect("user");

    idp.set_omit_id_token_on_refresh(true);
    idp.set_perms(&["member"]);
    expire_grants(&db.conn).await?;
    let (status, body) = me(&router, &cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["roles"], json!(["member", "admin"]), "snapshot kept");
    assert_eq!(idp.refresh_calls(), 1);
    let after = users::Entity::find().one(&db.conn).await?.expect("user");
    assert_eq!(after.permissions_updated_at, before.permissions_updated_at);

    // Past SY_PERMS_TTL_HOURS (default 7 days) the snapshot is no longer trusted.
    users::Entity::update_many()
        .col_expr(
            users::Column::PermissionsUpdatedAt,
            Expr::value(Utc::now() - chrono::Duration::days(8)),
        )
        .exec(&db.conn)
        .await?;
    assert_eq!(me(&router, &cookie).await.0, StatusCode::UNAUTHORIZED);
    db.teardown().await
}

/// A refreshed ID token without the `SY_OIDC_PERMS_CLAIM` claim is the IdP saying "no
/// permissions": the snapshot becomes empty and, lacking `member`, the session stops at once.
#[tokio::test]
async fn a_refreshed_id_token_without_the_claim_empties_the_snapshot() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let idp = MockIdp::start().await;
    let router = build_router(flow::state(&idp, &db.conn)?);
    let cookie = login_as(&router, &idp, "erin", &["member", "admin"])
        .await
        .expect("login");

    idp.set_omit_perms_claim(true);
    expire_grants(&db.conn).await?;
    assert_eq!(me(&router, &cookie).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(idp.refresh_calls(), 1);
    let user = users::Entity::find().one(&db.conn).await?.expect("user");
    assert_eq!(json!(user.permissions), json!([]), "snapshot overwritten");
    db.teardown().await
}
