//! Space system tokens (identity §2, roadmap 2d): only an admin issues one, for an explicit list
//! of space endpoints with an expiry; listed and revoked by admins. Skipped without
//! `TEST_DATABASE_URL`.

mod common;
mod fixture;
mod nested_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::json;

use switchyard::model::{EndpointItem, Scope};

use nested_support::{endpoint, slug, world};

#[tokio::test]
async fn only_an_admin_mints_a_space_token_and_only_a_well_formed_one() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    let (user, member) = w.cookie(&["member", "approver"]).await?;
    w.stores
        .endpoint()
        .create(&endpoint(
            Scope::User(user),
            "mine",
            vec![EndpointItem::Endpoint(slug("b"))],
        ))
        .await?;
    let mint = |cookie: String, body: serde_json::Value| {
        let w = &w;
        async move {
            w.json(Method::POST, "/api/tokens", None, Some(&cookie), Some(body))
                .await
        }
    };
    let good = json!({"label": "ci", "scope": "space", "endpoints": ["a"], "expires_in_days": 30});
    assert_eq!(
        mint(member.clone(), good.clone()).await.0,
        StatusCode::FORBIDDEN
    );

    let admin = w.admin_cookie.clone();
    for (body, why) in [
        (
            json!({"label": "x", "scope": "space", "endpoints": [], "expires_in_days": 30}),
            "no endpoint",
        ),
        (
            json!({"label": "x", "scope": "space", "endpoints": ["a"]}),
            "no expiry",
        ),
        (
            json!({"label": "x", "scope": "space", "endpoints": ["mine"], "expires_in_days": 30}),
            "a personal endpoint",
        ),
        (
            json!({"label": "x", "scope": "space", "endpoints": ["a"], "expires_in_days": 30, "control_plane": true}),
            "the control plane",
        ),
    ] {
        let (status, body) = mint(admin.clone(), body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{why}: {body:?}");
    }

    let (status, minted) = mint(admin.clone(), good).await;
    assert_eq!(status, StatusCode::CREATED, "{minted:?}");
    let id = minted["id"].as_str().unwrap_or_default().to_owned();
    let token = minted["token"].as_str().unwrap_or_default().to_owned();

    let (_, listed) = w
        .json(
            Method::GET,
            "/api/tokens?scope=space",
            None,
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(listed[0]["id"], json!(id));
    assert_eq!(listed[0]["scope"], json!("space"));
    assert_eq!(
        w.json(
            Method::GET,
            "/api/tokens?scope=space",
            None,
            Some(&member),
            None
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );

    // A space token is no session: the admin API stays closed to it.
    let (status, _) = w
        .json(Method::GET, "/api/runs", Some(&token), None, None)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    assert_eq!(
        w.json(
            Method::DELETE,
            &format!("/api/tokens/{id}"),
            None,
            Some(&member),
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        w.json(
            Method::DELETE,
            &format!("/api/tokens/{id}"),
            None,
            Some(&admin),
            None
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let (status, _) = w
        .json(
            Method::POST,
            "/api/v1/a/fetch",
            Some(&token),
            None,
            Some(json!({"id": "1"})),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "revoked at once");
    w.db.teardown().await
}
