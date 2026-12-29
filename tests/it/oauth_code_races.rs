//! Issue #73, the authorization-code side: a code redeems exactly once even under concurrency,
//! a replay of a used code revokes what its redemption issued (RFC 6749 §4.1.2), and the code
//! is bound to its client — `client_id` is required and must match (§4.1.3).

use crate::oauth_harness as harness;
use crate::wire;

use anyhow::Result;
use axum::Router;
use axum::http::StatusCode;
use sea_orm::{ConnectionTrait, Statement};
use serde_json::{Value, json};
use uuid::Uuid;

use harness::{Harness, authorize_code, login_cookie, register_public_client, setup};
use wire::{post_form, qs};

async fn exchange(
    router: &Router,
    code: &str,
    verifier: &str,
    client_id: Option<&str>,
) -> (StatusCode, Value) {
    let mut pairs = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("code_verifier", verifier),
    ];
    if let Some(client_id) = client_id {
        pairs.push(("client_id", client_id));
    }
    let (status, _headers, body) = post_form(router, "/oauth/token", &qs(&pairs), None).await;
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

async fn live_tokens(h: &Harness) -> Result<i64> {
    let row =
        h.db.conn
            .query_one(Statement::from_string(
                h.db.conn.get_database_backend(),
                "SELECT count(*) AS n FROM oauth_tokens WHERE NOT revoked",
            ))
            .await?
            .ok_or_else(|| anyhow::anyhow!("a count row"))?;
    Ok(row.try_get("", "n")?)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_concurrent_redemptions_of_one_code_issue_at_most_one_pair() -> Result<()> {
    let h = setup().await?;
    let cookie = login_cookie(&h, "race-code@example.com").await?;
    let client = register_public_client(&h).await?.to_string();
    let (code, verifier) = authorize_code(&h, &cookie, client.parse()?).await?;

    let (a, b) = tokio::join!(
        exchange(&h.router, &code, &verifier, Some(&client)),
        exchange(&h.router, &code, &verifier, Some(&client)),
    );
    let mut statuses = [a.0, b.0];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::BAD_REQUEST]);
    let loser = if a.0 == StatusCode::OK { &b.1 } else { &a.1 };
    assert_eq!(loser["error"], json!("invalid_grant"));

    // The loser presented a used code: a replay, so the winner's pair is revoked too.
    assert_eq!(live_tokens(&h).await?, 0, "the replay must revoke the pair");

    h.db.teardown().await
}

#[tokio::test]
async fn replaying_a_redeemed_code_revokes_the_tokens_it_issued() -> Result<()> {
    let h = setup().await?;
    let cookie = login_cookie(&h, "replay-revoke@example.com").await?;
    let client = register_public_client(&h).await?;
    // A second, unrelated authorization of the same client must survive the replay.
    let (other_code, other_verifier) = authorize_code(&h, &cookie, client).await?;
    let (code, verifier) = authorize_code(&h, &cookie, client).await?;
    let client = client.to_string();

    let (status, _) = exchange(&h.router, &other_code, &other_verifier, Some(&client)).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = exchange(&h.router, &code, &verifier, Some(&client)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(live_tokens(&h).await?, 2);

    let (status, doc) = exchange(&h.router, &code, &verifier, Some(&client)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(doc["error"], json!("invalid_grant"));
    assert_eq!(
        live_tokens(&h).await?,
        1,
        "only the replayed code's pair is revoked"
    );

    h.db.teardown().await
}

#[tokio::test]
async fn a_code_exchange_without_client_id_is_refused_and_leaves_the_code_alone() -> Result<()> {
    let h = setup().await?;
    let cookie = login_cookie(&h, "no-client-id@example.com").await?;
    let client = register_public_client(&h).await?;
    let (code, verifier) = authorize_code(&h, &cookie, client).await?;

    let (status, doc) = exchange(&h.router, &code, &verifier, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(doc["error"], json!("invalid_request"));

    // A malformed request never reaches the code, so the client can still redeem it.
    let (status, _) = exchange(&h.router, &code, &verifier, Some(&client.to_string())).await;
    assert_eq!(status, StatusCode::OK);

    h.db.teardown().await
}

#[tokio::test]
async fn a_code_exchanged_by_another_client_is_refused_and_burned() -> Result<()> {
    let h = setup().await?;
    let cookie = login_cookie(&h, "other-client@example.com").await?;
    let client = register_public_client(&h).await?;
    let other = register_public_client(&h).await?;
    let (code, verifier) = authorize_code(&h, &cookie, client).await?;

    for wrong in [
        other.to_string(),
        Uuid::new_v4().to_string(),
        "garbage".into(),
    ] {
        let (status, doc) = exchange(&h.router, &code, &verifier, Some(&wrong)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}");
        assert_eq!(doc["error"], json!("invalid_grant"), "{wrong}");
    }
    // Single attempt: the mismatch burned the code, the rightful client gets nothing either.
    let (status, _) = exchange(&h.router, &code, &verifier, Some(&client.to_string())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(live_tokens(&h).await?, 0);

    h.db.teardown().await
}
