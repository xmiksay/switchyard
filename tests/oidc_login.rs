//! The OIDC login (identity §2, roadmap 2a) through the real router against the mock IdP:
//! scopes and nonce, the permission snapshot from the ID token, the session grant (sealed), and
//! the gate running before any user row exists. Skipped without `TEST_DATABASE_URL`.

mod common;

#[path = "oidc_support/flow.rs"]
mod flow;
#[path = "oidc_support/idp.rs"]
mod idp;
#[path = "oidc_support/idp_grants.rs"]
mod idp_grants;
#[path = "oauth_support/wire.rs"]
mod wire;

use anyhow::Result;
use axum::http::StatusCode;
use base64::Engine as _;
use sea_orm::EntityTrait;

use switchyard::entity::{grants, sessions, users};
use switchyard::server::build_router;

use common::ScratchDb;
use flow::{CLIENT_SECRET, callback, login_as, start};
use idp::MockIdp;

#[tokio::test]
async fn login_stores_the_snapshot_and_a_sealed_grant_and_never_leaks_secrets() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let idp = MockIdp::start().await;
    let state = flow::state(&idp, &db.conn)?;
    let router = build_router(state.clone());

    let s = start(&router, "/dest").await;
    assert_eq!(
        s.scope,
        "openid profile email offline_access api://switchyard/access"
    );
    idp.expect_login(&s.code_challenge, &s.nonce);
    idp.set_identity(
        "sub-1",
        "person@example.com",
        &["member", "endpoint.crm.call"],
    );
    let (location, session) = callback(&router, &s, &s.state).await;
    assert_eq!(location, "/dest");
    let session = session.expect("a session cookie");

    let user = users::Entity::find()
        .one(&state.db)
        .await?
        .expect("user row");
    assert_eq!(user.oidc_subject.as_deref(), Some("sub-1"));
    assert_eq!(user.email.as_deref(), Some("person@example.com"));
    assert_eq!(
        user.permissions,
        serde_json::json!(["member", "endpoint.crm.call"])
    );
    assert!(user.password_hash.is_none());

    let grant = grants::Entity::find()
        .one(&state.db)
        .await?
        .expect("a session grant");
    let rt = idp.current_refresh_token().expect("issued a refresh token");
    assert!(
        !grant.refresh_token.to_string().contains(&rt),
        "the refresh token is sealed at rest"
    );
    let session_row = sessions::Entity::find()
        .one(&state.db)
        .await?
        .expect("session");
    assert_eq!(session_row.grant_id, Some(grant.id));

    let (status, _, me) = wire::get(&router, "/api/me", Some(&session)).await;
    assert_eq!(status, StatusCode::OK);
    let me: serde_json::Value = serde_json::from_slice(&me)?;
    assert_eq!(
        me["perms"],
        serde_json::json!(["member", "endpoint.crm.call"])
    );
    assert_eq!(me["roles"], serde_json::json!(["member"]));

    let expected_basic = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD
            .encode(format!("{}:{CLIENT_SECRET}", idp::CLIENT_ID))
    );
    assert!(idp.seen_token_auth_headers().contains(&expected_basic));
    assert!(!format!("{:?}", state.cfg.oidc).contains(CLIENT_SECRET));
    let rows = format!(
        "{:?}{:?}",
        users::Entity::find().all(&state.db).await?,
        grants::Entity::find().all(&state.db).await?
    );
    assert!(!rows.contains(CLIENT_SECRET));

    // Logout ends the session and deletes its grant.
    let (status, _, _) = wire::get(&router, "/logout", Some(&session)).await;
    assert!(status.is_redirection());
    assert!(grants::Entity::find().one(&state.db).await?.is_none());
    let (status, _, _) = wire::get(&router, "/api/me", Some(&session)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    db.teardown().await
}

/// design §3: no `member`, no login — and no user row is ever written for the attempt.
#[tokio::test]
async fn a_claim_without_member_is_refused_before_a_user_row_exists() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let idp = MockIdp::start().await;
    let state = flow::state(&idp, &db.conn)?;
    let router = build_router(state.clone());

    let session = login_as(&router, &idp, "outsider", &["admin", "endpoint.crm.call"]).await;
    assert!(session.is_none());
    assert!(users::Entity::find().one(&state.db).await?.is_none());
    assert!(grants::Entity::find().one(&state.db).await?.is_none());
    db.teardown().await
}

#[tokio::test]
async fn a_disabled_account_cannot_sign_in_again() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let idp = MockIdp::start().await;
    let state = flow::state(&idp, &db.conn)?;
    let router = build_router(state.clone());

    login_as(&router, &idp, "alice", &["member"])
        .await
        .expect("first login");
    let user = users::Entity::find().one(&state.db).await?.expect("user");
    state.stores().user().set_disabled(user.id, true).await?;
    assert!(
        login_as(&router, &idp, "alice", &["member"])
            .await
            .is_none()
    );
    state.stores().user().set_disabled(user.id, false).await?;
    assert!(
        login_as(&router, &idp, "alice", &["member"])
            .await
            .is_some()
    );
    db.teardown().await
}

#[tokio::test]
async fn a_wrong_state_or_a_replayed_nonce_is_refused() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let idp = MockIdp::start().await;
    let state = flow::state(&idp, &db.conn)?;
    let router = build_router(state.clone());

    let s = start(&router, "/dest").await;
    idp.expect_login(&s.code_challenge, &s.nonce);
    idp.set_identity("sub-x", "x@example.com", &["member"]);
    let (location, session) = callback(&router, &s, "not-the-real-state").await;
    assert!(location.starts_with("/login"), "{location}");
    assert!(session.is_none());

    let s = start(&router, "/dest").await;
    // The IdP returns a token carrying some other flow's nonce.
    idp.expect_login(&s.code_challenge, "nonce-of-another-flow");
    let (location, session) = callback(&router, &s, &s.state).await;
    assert!(location.starts_with("/login"), "{location}");
    assert!(session.is_none());
    assert!(users::Entity::find().one(&state.db).await?.is_none());
    db.teardown().await
}

#[tokio::test]
async fn a_code_verifier_that_does_not_match_the_challenge_is_refused() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let idp = MockIdp::start().await;
    let state = flow::state(&idp, &db.conn)?;
    let router = build_router(state.clone());

    let s = start(&router, "/dest").await;
    idp.expect_login("a-challenge-the-verifier-cannot-produce", &s.nonce);
    idp.set_identity("sub-y", "y@example.com", &["member"]);
    let (location, session) = callback(&router, &s, &s.state).await;
    assert!(location.starts_with("/login"));
    assert!(session.is_none());
    db.teardown().await
}
