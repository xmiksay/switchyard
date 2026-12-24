//! `server::auth`/`server::principal` against a real scratch Postgres: bearer resolution, the
//! single account gate (`member`, `disabled_at`) on every entry point, and sessions. Skipped when
//! `TEST_DATABASE_URL` is unset — see `tests/common/mod.rs`.

mod common;

use anyhow::Result;
use axum::http::{HeaderMap, HeaderValue, header};
use chrono::{Duration as ChronoDuration, Utc};
use common::ScratchDb;
use sea_orm::EntityTrait;

use switchyard::config::Config;
use switchyard::entity::{service_tokens, users};
use switchyard::server::{AppState, auth, login};
use switchyard::store::Stores;

fn state(db: &ScratchDb) -> AppState {
    db.app_state(Config {
        base_url: "http://test.local:8080".into(),
        ..Config::for_tests()
    })
}

fn bearer_headers(token: &str) -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}")).expect("token is always valid ASCII"),
    );
    h
}

#[tokio::test]
async fn minted_token_resolves_revoked_and_expired_do_not() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let state = state(&db);
    let user_id = db.create_user().await?;

    let minted = stores
        .service_token()
        .mint(user_id, "ci".into(), None, Default::default(), false)
        .await?;
    let headers = bearer_headers(&minted.plaintext);
    let credential = auth::authenticate_bearer(&state, &headers)
        .await
        .map_err(|_| anyhow::anyhow!("expected the minted token to authenticate"))?;
    assert_eq!(credential.caller.id(), user_id);
    assert_eq!(
        credential.caller.principal.endpoint_grants,
        auth::EndpointGrants::All
    );
    assert!(
        credential
            .caller
            .principal
            .perms
            .raw()
            .contains(&"member".to_owned())
    );
    assert!(!credential.control_plane);

    stores.service_token().revoke(minted.record.id).await?;
    assert!(auth::authenticate_bearer(&state, &headers).await.is_err());

    let expired = stores
        .service_token()
        .mint(
            user_id,
            "expiring".into(),
            Some(Utc::now() - ChronoDuration::seconds(1)),
            Default::default(),
            false,
        )
        .await?;
    assert!(
        auth::authenticate_bearer(&state, &bearer_headers(&expired.plaintext))
            .await
            .is_err()
    );
    db.teardown().await
}

/// The single gate (design §3, identity §7): a disabled owner, or one without `member`, has no
/// working credential of any kind; `enable` brings a service token back (roadmap O5).
#[tokio::test]
async fn the_account_gate_applies_to_service_tokens_and_sessions_alike() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let state = state(&db);
    let user_id = db.create_user().await?;
    let token = stores
        .service_token()
        .mint(user_id, "t".into(), None, Default::default(), false)
        .await?
        .plaintext;
    let cookie =
        auth::create_session(&db.conn, user_id, None, std::time::Duration::from_secs(60)).await?;
    assert!(
        auth::authenticate_bearer(&state, &bearer_headers(&token))
            .await
            .is_ok()
    );
    assert!(auth::resolve_session(&state, &cookie).await?.is_some());

    stores.user().set_disabled(user_id, true).await?;
    assert!(
        auth::authenticate_bearer(&state, &bearer_headers(&token))
            .await
            .is_err()
    );
    assert!(auth::resolve_session(&state, &cookie).await?.is_none());

    stores.user().set_disabled(user_id, false).await?;
    assert!(
        auth::authenticate_bearer(&state, &bearer_headers(&token))
            .await
            .is_ok()
    );

    stores
        .user()
        .set_permissions(user_id, &["admin".into()])
        .await?;
    assert!(
        auth::authenticate_bearer(&state, &bearer_headers(&token))
            .await
            .is_err(),
        "no `member`, no access — even with `admin`"
    );
    db.teardown().await
}

#[tokio::test]
async fn service_tokens_row_never_contains_the_plaintext() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let user_id = db.create_user().await?;
    let minted = stores
        .service_token()
        .mint(user_id, "dump-test".into(), None, Default::default(), false)
        .await?;
    let row = service_tokens::Entity::find_by_id(minted.record.id)
        .one(&db.conn)
        .await?
        .expect("row was just inserted");
    let dump = format!("{row:?}");
    assert!(
        !dump.contains(&minted.plaintext),
        "plaintext leaked: {dump}"
    );
    assert_ne!(row.token_hash, minted.plaintext);
    db.teardown().await
}

#[tokio::test]
async fn a_missing_or_bad_bearer_token_gets_a_401_challenge() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let state = state(&db);
    let expected = format!(
        "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource\"",
        state.cfg.base_url
    );
    let Err(no_header) = auth::authenticate_bearer(&state, &HeaderMap::new()).await else {
        panic!("no header must be refused");
    };
    assert_eq!(no_header.www_authenticate, expected);
    let Err(bad) = auth::authenticate_bearer(&state, &bearer_headers("not-a-real-token")).await
    else {
        panic!("a bad token must be refused");
    };
    assert_eq!(bad.www_authenticate, expected);
    db.teardown().await
}

#[tokio::test]
async fn password_verification_and_the_stored_hash() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let password = "correct horse battery staple";
    let user_id = db.create_user().await?;
    let user = stores.user().get_by_id(user_id).await?.expect("user");
    let email = user.email.expect("password users have an email");
    assert!(
        stores
            .user()
            .verify_password(&email, password)
            .await?
            .is_some()
    );
    assert!(
        stores
            .user()
            .verify_password(&email, "wrong")
            .await?
            .is_none()
    );
    let row = users::Entity::find_by_id(user_id)
        .one(&db.conn)
        .await?
        .expect("user");
    let stored_hash = row.password_hash.expect("password-based user has a hash");
    assert!(!stored_hash.contains(password));
    db.teardown().await
}

#[tokio::test]
async fn a_session_round_trips_and_logout_invalidates_it() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let state = state(&db);
    let user_id = db.create_user().await?;
    let cookie = auth::create_session(
        &db.conn,
        user_id,
        None,
        std::time::Duration::from_secs(3600),
    )
    .await?;
    let caller = auth::resolve_session(&state, &cookie)
        .await?
        .expect("freshly created session resolves");
    assert_eq!(caller.id(), user_id);
    assert_eq!(
        caller.kind,
        switchyard::server::identity::CallerKind::Session
    );
    auth::delete_session(&state.stores(), &cookie).await?;
    assert!(auth::resolve_session(&state, &cookie).await?.is_none());
    db.teardown().await
}

#[test]
fn next_param_rejects_open_redirects_and_accepts_a_same_site_path() {
    assert_eq!(login::validate_next(Some("//evil.com")), None);
    assert_eq!(login::validate_next(Some("https://evil.com")), None);
    assert_eq!(login::validate_next(Some("/runs")), Some("/runs"));
}
