//! Remembered OAuth consents are per RFC 8707 resource (m0014, m0015): the same resource skips
//! the consent screen, another one asks, and consents for two endpoints coexist.

use crate::oauth_harness as harness;
use crate::wire;

use anyhow::Result;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::{Value, json};
use switchyard::store::NewOauthClient;

use harness::{REDIRECT_URI, login_cookie, setup};
use wire::{get, location, pkce_pair, post_form, qs, send};

const CONSENT: &str = "/oauth/consent?request_id=";

/// Registers a client and returns an `/oauth/authorize` URI builder for it.
async fn client(router: &Router) -> Result<impl Fn(Option<&str>) -> String> {
    let request = Request::builder()
        .method("POST")
        .uri("/oauth/register")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(
            &json!({ "redirect_uris": [REDIRECT_URI] }),
        )?))
        .expect("valid request");
    let (_, _, body) = send(router, request).await;
    let client_id = serde_json::from_slice::<Value>(&body)?["client_id"]
        .as_str()
        .expect("client_id")
        .to_owned();
    let (_, challenge) = pkce_pair();
    Ok(move |resource: Option<&str>| {
        let mut params = vec![
            ("response_type", "code"),
            ("client_id", client_id.as_str()),
            ("redirect_uri", REDIRECT_URI),
            ("code_challenge", challenge.as_str()),
            ("scope", "mcp"),
        ];
        params.extend(resource.map(|r| ("resource", r)));
        format!("/oauth/authorize?{}", qs(&params))
    })
}

/// Where `/oauth/authorize` sends the user: the consent screen or straight back to the client.
async fn authorize(router: &Router, uri: &str, cookie: &str) -> String {
    let (_, headers, _) = get(router, uri, Some(cookie)).await;
    location(&headers)
}

/// Goes through the consent screen and approves.
async fn approve(router: &Router, uri: &str, cookie: &str) {
    let consent_uri = authorize(router, uri, cookie).await;
    let request_id = consent_uri
        .strip_prefix(CONSENT)
        .expect("the consent screen");
    let form = format!("request_id={request_id}&decision=approve");
    let (status, _, _) = post_form(router, "/oauth/consent", &form, Some(cookie)).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
}

/// The same resource skips the screen, a wider one (all of `/mcp`) asks again.
#[tokio::test]
async fn a_remembered_consent_does_not_widen_to_another_resource() -> Result<()> {
    let h = setup().await?;
    let cookie = login_cookie(&h, "resource@example.com").await?;
    let uri = client(&h.router).await?;
    let one = Some("http://localhost/mcp/crm");

    approve(&h.router, &uri(one), &cookie).await;
    let back = authorize(&h.router, &uri(one), &cookie).await;
    assert!(back.starts_with(REDIRECT_URI), "remembered");
    let back = authorize(&h.router, &uri(None), &cookie).await;
    assert!(back.starts_with(CONSENT), "all of /mcp is asked for again");
    h.db.teardown().await
}

/// Consents for `/mcp/a` and `/mcp/b` are both remembered: switching between them never asks
/// again, while a consent for `a` alone never grants `b`.
#[tokio::test]
async fn consents_for_two_resources_are_both_remembered() -> Result<()> {
    let h = setup().await?;
    let cookie = login_cookie(&h, "per-resource@example.com").await?;
    let uri = client(&h.router).await?;
    let (a, b) = (
        Some("http://localhost/mcp/a"),
        Some("http://localhost/mcp/b"),
    );

    approve(&h.router, &uri(a), &cookie).await;
    let back = authorize(&h.router, &uri(b), &cookie).await;
    assert!(
        back.starts_with(CONSENT),
        "a consent for a does not grant b"
    );

    approve(&h.router, &uri(b), &cookie).await;
    for resource in [a, b, a, b] {
        let back = authorize(&h.router, &uri(resource), &cookie).await;
        assert!(back.starts_with(REDIRECT_URI), "{resource:?} remembered");
    }
    h.db.teardown().await
}

/// A repeated consent for the same resource (none included) updates its one row in place.
#[tokio::test]
async fn a_repeated_consent_keeps_one_row_per_resource() -> Result<()> {
    let h = setup().await?;
    let user = h.db.create_user().await?;
    let oauth = h.stores.oauth();
    let (client, _) = oauth
        .register_client(
            NewOauthClient {
                client_name: "repeat".into(),
                redirect_uris: vec![REDIRECT_URI.into()],
                grant_types: vec!["authorization_code".into()],
                token_endpoint_auth_method: "none".into(),
                scope: None,
            },
            false,
        )
        .await?;
    let a = Some("http://localhost/mcp/a");
    for resource in [None, a, None, a] {
        oauth
            .grant_consent(user, client.id, "mcp", resource, None)
            .await?;
    }
    for resource in [None, a] {
        assert!(oauth.has_consent(user, client.id, "mcp", resource).await?);
    }
    let rows =
        h.db.conn
            .query_one(Statement::from_string(
                DatabaseBackend::Postgres,
                "SELECT count(*)::bigint AS n FROM oauth_consents".to_owned(),
            ))
            .await?
            .expect("a count row")
            .try_get::<i64>("", "n")?;
    assert_eq!(rows, 2);
    h.db.teardown().await
}
