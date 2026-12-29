//! Issue #73 over HTTP: a code and a refresh token redeem exactly once even under concurrency,
//! a replay of a used code revokes what its redemption issued (RFC 6749 §4.1.2), and the code
//! is bound to its client — `client_id` is required and must match (§4.1.3). The store-level
//! proof that the second redemption really waits for the first is `oauth_family_lock`.

use crate::oauth_harness as harness;
use crate::wire;

use std::sync::Arc;

use anyhow::Result;
use axum::Router;
use axum::http::StatusCode;
use sea_orm::{ConnectionTrait, Statement};
use serde_json::{Value, json};
use tokio::sync::Barrier;
use uuid::Uuid;

use harness::{Harness, authorize_code, login_cookie, register_public_client, setup};
use wire::{post_form, qs};

/// Rounds per race test: each round is one fresh code or pair raced by two spawned requests.
const ROUNDS: usize = 10;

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

/// Sends `pairs` to `/oauth/token` from two spawned tasks released together by a barrier, and
/// returns both answers sorted by status (the `200` first).
async fn race(h: &Harness, pairs: Vec<(&'static str, String)>) -> Result<[(StatusCode, Value); 2]> {
    let barrier = Arc::new(Barrier::new(2));
    let spawn = || {
        let (router, barrier, pairs) = (h.router.clone(), barrier.clone(), pairs.clone());
        tokio::spawn(async move {
            let pairs: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (*k, v.as_str())).collect();
            barrier.wait().await;
            let (status, _headers, body) =
                post_form(&router, "/oauth/token", &qs(&pairs), None).await;
            (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
        })
    };
    let (a, b) = (spawn(), spawn());
    let mut answers = [a.await?, b.await?];
    answers.sort_by_key(|(status, _)| *status);
    Ok(answers)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_concurrent_redemptions_of_one_code_issue_at_most_one_pair() -> Result<()> {
    let h = setup().await?;
    let cookie = login_cookie(&h, "race-code@example.com").await?;
    let client = register_public_client(&h).await?;

    for round in 0..ROUNDS {
        let (code, verifier) = authorize_code(&h, &cookie, client).await?;
        let [won, lost] = race(
            &h,
            vec![
                ("grant_type", "authorization_code".into()),
                ("code", code),
                ("code_verifier", verifier),
                ("client_id", client.to_string()),
            ],
        )
        .await?;
        assert_eq!(won.0, StatusCode::OK, "round {round}");
        assert_eq!(lost.0, StatusCode::BAD_REQUEST, "round {round}");
        assert_eq!(lost.1["error"], json!("invalid_grant"), "round {round}");
        // The loser presented a used code: a replay, so the winner's pair is revoked too.
        assert_eq!(
            live_tokens(&h).await?,
            0,
            "round {round}: the replay revokes the pair"
        );
    }

    h.db.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_concurrent_rotations_have_one_winner_and_leave_no_live_pair() -> Result<()> {
    let h = setup().await?;
    let cookie = login_cookie(&h, "race-refresh@example.com").await?;
    let client = register_public_client(&h).await?;

    for round in 0..ROUNDS {
        let (code, verifier) = authorize_code(&h, &cookie, client).await?;
        let (status, doc) = exchange(&h.router, &code, &verifier, Some(&client.to_string())).await;
        assert_eq!(status, StatusCode::OK, "round {round}");
        let refresh_token = doc["refresh_token"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("no refresh_token"))?
            .to_owned();

        let [won, lost] = race(
            &h,
            vec![
                ("grant_type", "refresh_token".into()),
                ("refresh_token", refresh_token),
                ("client_id", client.to_string()),
            ],
        )
        .await?;
        assert_eq!(won.0, StatusCode::OK, "round {round}");
        assert_eq!(lost.0, StatusCode::BAD_REQUEST, "round {round}");
        // The loser is reuse: the family dies, the winner's fresh pair with it.
        assert_eq!(
            live_tokens(&h).await?,
            0,
            "round {round}: the lost race revokes the family"
        );
    }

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
