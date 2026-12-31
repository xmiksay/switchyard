//! Integration tests for chunk C12's `refresh_token` grant: rotation, family reuse
//! detection, and the absolute family TTL — split out of `tests/oauth.rs` to respect the
//! workspace's 400-line cap, same as the `server::oauth::refresh` module these exercise.

use crate::common;

use crate::wire;

use anyhow::Result;
use axum::Router;
use axum::http::StatusCode;
use chrono::Utc;
use sea_orm::{ConnectionTrait, Statement};
use serde_json::Value;

use switchyard::config::Config;
use switchyard::resolve::PlanCache;
use switchyard::server::auth::SESSION_COOKIE_NAME;
use switchyard::server::{self, AppState};
use switchyard::store::{NewOauthClient, NewUser, Stores};

use common::ScratchDb;
use wire::{get, location, pkce_pair, post_form, urldecode, urlenc};

const REDIRECT_URI: &str = "http://client.example/callback";

struct Harness {
    db: ScratchDb,
    router: Router,
    client_id: String,
}

/// Registers a client + user, drives the authorize/consent/code/token dance once through the
/// real HTTP router, and returns the resulting `(access_token, refresh_token)` — every test in
/// this file only cares about what happens *after* that pair exists.
async fn setup_with_initial_pair() -> Result<(Harness, String, String)> {
    let db = ScratchDb::create().await?;
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());

    let user = stores
        .user()
        .create(NewUser {
            email: "refresh@example.com".into(),
            password: switchyard::secret::Secret::for_tests("correct horse battery staple"),
            perms: vec!["member".to_owned()],
        })
        .await?;
    let session = switchyard::server::auth::create_session(
        &db.conn,
        user.id,
        None,
        std::time::Duration::from_secs(3600),
    )
    .await?;
    let cookie = format!("{SESSION_COOKIE_NAME}={session}");

    let (client, _) = stores
        .oauth()
        .register_client(
            NewOauthClient {
                client_name: "cc".into(),
                redirect_uris: vec![REDIRECT_URI.into()],
                grant_types: vec!["authorization_code".into(), "refresh_token".into()],
                token_endpoint_auth_method: "none".into(),
                scope: None,
            },
            false,
        )
        .await?;

    let cfg = Config::from_lookup(|k| match k {
        "DATABASE_URL" => Some("postgres://unused/unused".to_owned()),
        "SY_SECRET_KEYS" => Some(switchyard::secret::TEST_SECRET_KEYS.to_owned()),
        "SY_BASE_URL" => Some("http://test.local".to_owned()),
        // Test users are password accounts, inert with password login off.
        "SY_PASSWORD_LOGIN" => Some("true".to_owned()),
        _ => None,
    })?;
    let state = AppState::new(
        db.conn.clone(),
        std::sync::Arc::new(cfg),
        std::sync::Arc::new(dummy_upstream_pool()),
        std::sync::Arc::new(PlanCache::new()),
    )?;
    let router = Router::new()
        .merge(server::oauth::router())
        .with_state(state);

    let (verifier, challenge) = pkce_pair();
    let authorize_uri = format!(
        "/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256",
        client.id,
        urlenc(REDIRECT_URI),
        urlenc(&challenge),
    );
    let (_status, headers, _body) = get(&router, &authorize_uri, Some(&cookie)).await;
    let consent_uri = location(&headers);
    let request_id = consent_uri
        .strip_prefix("/oauth/consent?request_id=")
        .expect("request_id in the redirect");
    let form = format!("request_id={request_id}&decision=approve");
    let (_status, headers, _body) =
        post_form(&router, "/oauth/consent", &form, Some(&cookie)).await;
    let redirect = location(&headers);
    let code = urldecode(
        redirect
            .split("code=")
            .nth(1)
            .expect("code param")
            .split('&')
            .next()
            .expect("code value"),
    );

    let token_body = format!(
        "grant_type=authorization_code&code={}&code_verifier={verifier}&client_id={}",
        urlenc(&code),
        client.id
    );
    let (status, _headers, body) = post_form(&router, "/oauth/token", &token_body, None).await;
    assert_eq!(status, StatusCode::OK, "initial code exchange must succeed");
    let doc: Value = serde_json::from_slice(&body)?;
    let access = doc["access_token"]
        .as_str()
        .expect("access_token")
        .to_owned();
    let refresh = doc["refresh_token"]
        .as_str()
        .expect("refresh_token")
        .to_owned();

    Ok((
        Harness {
            db,
            router,
            client_id: client.id.to_string(),
        },
        access,
        refresh,
    ))
}

/// No outbound HTTP happens in any test in this file (only the token endpoint is exercised),
/// so an empty pool with no DNS backend is a safe placeholder — `AppState` still needs one.
fn dummy_upstream_pool() -> switchyard::http::UpstreamPool {
    switchyard::http::UpstreamPool::new(
        std::sync::Arc::new(switchyard::http::StaticDns::new()),
        switchyard::http::SsrfPolicy {
            allow_loopback: true,
        },
    )
}

async fn refresh(h: &Harness, refresh_token: &str) -> (StatusCode, Value) {
    refresh_as(h, refresh_token, &h.client_id).await
}

async fn refresh_as(h: &Harness, refresh_token: &str, client_id: &str) -> (StatusCode, Value) {
    let body = format!(
        "grant_type=refresh_token&refresh_token={}&client_id={}",
        urlenc(refresh_token),
        urlenc(client_id)
    );
    let (status, _headers, body) = post_form(&h.router, "/oauth/token", &body, None).await;
    let doc = serde_json::from_slice(&body).unwrap_or(Value::Null);
    (status, doc)
}

#[tokio::test]
async fn refresh_rotates_and_the_old_token_stops_working() -> Result<()> {
    let (h, _access, refresh_token) = setup_with_initial_pair().await?;

    let (status, doc) = refresh(&h, &refresh_token).await;
    assert_eq!(status, StatusCode::OK);
    let new_refresh = doc["refresh_token"]
        .as_str()
        .expect("a rotated refresh_token")
        .to_owned();
    assert_ne!(new_refresh, refresh_token, "rotation must mint a new value");
    assert!(doc["access_token"].as_str().is_some());

    // The old refresh token is gone the moment it rotated — using it again is reuse, not "one
    // of two valid tokens".
    let (status, _doc) = refresh(&h, &refresh_token).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    h.db.teardown().await
}

#[tokio::test]
async fn reusing_a_rotated_refresh_token_revokes_the_whole_family() -> Result<()> {
    let (h, _access, refresh_token) = setup_with_initial_pair().await?;

    let (status, doc) = refresh(&h, &refresh_token).await;
    assert_eq!(status, StatusCode::OK);
    let rotated = doc["refresh_token"]
        .as_str()
        .expect("rotated token")
        .to_owned();

    // Replaying the now-revoked original: refused, and must revoke the *entire* family —
    // the one behaviour that turns a stolen token from a persistent compromise into a
    // detected one.
    let (status, _doc) = refresh(&h, &refresh_token).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Proof the whole family died, not just the reused row: the token that *did* rotate
    // successfully a moment ago must now also be dead.
    let (status, _doc) = refresh(&h, &rotated).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "reuse must revoke every token in the family, including ones that rotated cleanly"
    );

    h.db.teardown().await
}

/// Issue #76: the absolute lifetime is refused before the burn — no successor is minted — and
/// the family ends there: revoked whole, so its last access token stops resolving too (and its
/// MCP grant goes with retention). Presenting the token again changes nothing.
#[tokio::test]
async fn a_family_older_than_the_absolute_ttl_is_refused_and_revoked_without_minting() -> Result<()>
{
    let (h, access, refresh_token) = setup_with_initial_pair().await?;
    let oauth = Stores::for_tests(h.db.conn.clone()).oauth();
    assert!(oauth.resolve_access_token(&access).await?.is_some());

    // Backdate every row belonging to this token's family so its origin looks 31 days old —
    // there is no store API to do this (rows are always inserted with `now()`), and doing it
    // via raw SQL against the scratch DB is the established pattern for this kind of
    // otherwise-unreachable state (see `tests/store.rs`'s malformed-JSONB test).
    let backdated = Utc::now() - chrono::Duration::days(31);
    h.db.conn
        .execute(Statement::from_sql_and_values(
            h.db.conn.get_database_backend(),
            "UPDATE oauth_tokens SET created_at = $1",
            [backdated.into()],
        ))
        .await?;

    for attempt in 0..2 {
        let (status, doc) = refresh(&h, &refresh_token).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "attempt {attempt}");
        assert_eq!(doc["error"], serde_json::json!("invalid_grant"));
    }
    let row =
        h.db.conn
            .query_one(Statement::from_string(
                h.db.conn.get_database_backend(),
                "SELECT count(*) AS n, bool_and(revoked) AS revoked FROM oauth_tokens",
            ))
            .await?
            .expect("a row");
    assert_eq!(
        (
            row.try_get::<i64>("", "n")?,
            row.try_get::<bool>("", "revoked")?
        ),
        (1, true),
        "the one pair is revoked and nothing was minted"
    );
    assert!(
        oauth.resolve_access_token(&access).await?.is_none(),
        "the family's last access token is dead"
    );

    h.db.teardown().await
}

/// A refresh row without an expiry has no refresh token in practice (`insert_token`); one forged
/// with a hash is refused, never read as "never expires" (#76).
#[tokio::test]
async fn a_refresh_token_without_an_expiry_is_refused() -> Result<()> {
    let (h, _access, refresh_token) = setup_with_initial_pair().await?;
    h.db.conn
        .execute_unprepared("UPDATE oauth_tokens SET refresh_expires_at = NULL")
        .await?;
    let (status, doc) = refresh(&h, &refresh_token).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(doc["error"], serde_json::json!("invalid_grant"));
    h.db.teardown().await
}

/// Issue #73: a refresh token is bound to its client — another or a missing `client_id` is
/// refused without rotating, and the rightful client can still use it afterwards.
#[tokio::test]
async fn a_refresh_by_another_or_no_client_is_refused_without_rotating() -> Result<()> {
    let (h, _access, refresh_token) = setup_with_initial_pair().await?;

    for wrong in [uuid::Uuid::new_v4().to_string(), "garbage".to_owned()] {
        let (status, doc) = refresh_as(&h, &refresh_token, &wrong).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}");
        assert_eq!(doc["error"], serde_json::json!("invalid_grant"), "{wrong}");
    }
    let body = format!(
        "grant_type=refresh_token&refresh_token={}",
        urlenc(&refresh_token)
    );
    let (status, _headers, body) = post_form(&h.router, "/oauth/token", &body, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let doc: Value = serde_json::from_slice(&body)?;
    assert_eq!(doc["error"], serde_json::json!("invalid_request"));

    let (status, _doc) = refresh(&h, &refresh_token).await;
    assert_eq!(status, StatusCode::OK, "a refused attempt must not burn it");

    h.db.teardown().await
}

/// Issue #73: reuse is detected whoever presents the token — a `client_id` that is no uuid
/// rotates nothing, but replaying a rotated-away token with it still kills the family.
#[tokio::test]
async fn replaying_a_rotated_token_with_a_malformed_client_id_still_revokes_the_family()
-> Result<()> {
    let (h, _access, refresh_token) = setup_with_initial_pair().await?;
    let (status, doc) = refresh(&h, &refresh_token).await;
    assert_eq!(status, StatusCode::OK);
    let rotated = doc["refresh_token"]
        .as_str()
        .expect("rotated token")
        .to_owned();

    let (status, doc) = refresh_as(&h, &refresh_token, "garbage").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(doc["error"], serde_json::json!("invalid_grant"));

    let (status, _doc) = refresh(&h, &rotated).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "the reuse must kill the family"
    );
    h.db.teardown().await
}
