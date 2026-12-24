//! Spaces and claims on the admin API (roadmap 2a): slugs are unique across every scope, only
//! `admin` writes the space until 2c, and no claim ever reaches another user's personal object
//! (an `admin` may only read its metadata). Skipped without `TEST_DATABASE_URL`.

mod api_support;
mod common;
mod fixture;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use api_support::{Harness, admin, as_cookie, setup};

fn service(slug: &str, scope: &str) -> Value {
    json!({
        "slug": slug,
        "scope": scope,
        "base_url": format!("https://{slug}.example.com"),
        "origin_allowlist": [format!("https://{slug}.example.com")],
        "timeout_ms": 1000,
        "max_concurrency": 1,
        "max_response_bytes": 1000
    })
}

fn endpoint(slug: &str, scope: &str) -> Value {
    json!({"slug": slug, "scope": scope, "items": []})
}

async fn post(h: &Harness, cookie: &str, path: &str, body: Value) -> (StatusCode, Value) {
    as_cookie(h, cookie, Method::POST, path, Some(body)).await
}

#[tokio::test]
async fn slugs_are_unique_across_every_scope() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    let (_, alice) = h.cookie_for(&["member"]).await?;
    let (_, bob) = h.cookie_for(&["member"]).await?;
    assert_eq!(
        post(&h, &alice, "/api/services", service("demo", "personal"))
            .await
            .0,
        StatusCode::CREATED
    );
    let (status, body) = post(&h, &bob, "/api/services", service("demo", "personal")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body:?}");
    assert!(body.to_string().contains("already taken"), "{body:?}");
    let (status, _) = admin(
        &h,
        Method::POST,
        "/api/services",
        Some(service("demo", "space")),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "no shadowing between space and personal"
    );
    h.db.teardown().await
}

#[tokio::test]
async fn reserved_endpoint_slugs_are_refused() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    for slug in ["agents", "runs", "openapi"] {
        let (status, body) = admin(
            &h,
            Method::POST,
            "/api/endpoints",
            Some(endpoint(slug, "personal")),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{slug}: {body:?}");
    }
    h.db.teardown().await
}

/// roadmap 2c: `editor` and `admin` write the space (as drafts), every member reads it.
#[tokio::test]
async fn editor_and_admin_write_the_space() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    for perms in [&["member"][..], &["member", "approver"]] {
        let (_, cookie) = h.cookie_for(perms).await?;
        let (status, _) = post(&h, &cookie, "/api/services", service("nope", "space")).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{perms:?}");
    }
    let (_, editor) = h.cookie_for(&["member", "editor"]).await?;
    let (status, _) = post(&h, &editor, "/api/services", service("drafted", "space")).await;
    assert_eq!(status, StatusCode::CREATED, "an editor proposes a draft");
    let (status, _) = admin(
        &h,
        Method::POST,
        "/api/services",
        Some(service("shared", "space")),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (_, member) = h.cookie_for(&["member"]).await?;
    let (status, body) = as_cookie(&h, &member, Method::GET, "/api/services/shared", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["scope"], json!("space"));
    let (status, _) = as_cookie(&h, &member, Method::DELETE, "/api/services/shared", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, list) = as_cookie(&h, &member, Method::GET, "/api/services", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(list.to_string().contains("\"shared\""));
    h.db.teardown().await
}

/// roadmap 2a: a claim never grants access to another user's personal object.
#[tokio::test]
async fn claims_never_reach_another_users_personal_objects() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    let (_, alice) = h.cookie_for(&["member"]).await?;
    assert_eq!(
        post(
            &h,
            &alice,
            "/api/services",
            service("alice-svc", "personal")
        )
        .await
        .0,
        StatusCode::CREATED
    );
    assert_eq!(
        post(
            &h,
            &alice,
            "/api/endpoints",
            endpoint("alice-ep", "personal")
        )
        .await
        .0,
        StatusCode::CREATED
    );

    let (_, bob) = h
        .cookie_for(&[
            "member",
            "approver",
            "editor",
            "endpoint.alice-ep.call",
            "endpoint.alice-ep.review",
        ])
        .await?;
    for path in [
        "/api/services/alice-svc",
        "/api/endpoints/alice-ep",
        "/api/endpoints/alice-ep/plan",
    ] {
        let (status, _) = as_cookie(&h, &bob, Method::GET, path, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
    let (status, list) = as_cookie(&h, &bob, Method::GET, "/api/services", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!list.to_string().contains("alice-svc"));
    let (status, _) = as_cookie(&h, &bob, Method::DELETE, "/api/endpoints/alice-ep", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // An admin reads the metadata — and nothing more.
    let (status, body) = admin(&h, Method::GET, "/api/services/alice-svc", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["scope"], json!("personal"));
    let (status, _) = admin(&h, Method::GET, "/api/endpoints/alice-ep/plan", None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = admin(&h, Method::DELETE, "/api/services/alice-svc", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = admin(
        &h,
        Method::PUT,
        "/api/endpoints/alice-ep",
        Some(endpoint("alice-ep", "personal")),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = admin(
        &h,
        Method::POST,
        "/api/scripts/anything/test",
        Some(json!({"args": {}, "endpoint": "alice-ep"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "nobody test-runs another user's endpoint"
    );
    let (status, _) = admin(&h, Method::GET, "/api/endpoints/alice-ep/pack", None).await;
    assert_eq!(status, StatusCode::OK, "export is a read");
    h.db.teardown().await
}

/// design §2: the space never references a personal definition.
#[tokio::test]
async fn a_space_definition_cannot_reference_a_personal_one() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    assert_eq!(
        admin(
            &h,
            Method::POST,
            "/api/services",
            Some(service("mine", "personal"))
        )
        .await
        .0,
        StatusCode::CREATED
    );
    let call = json!({
        "slug": "mine-call",
        "service": "mine",
        "method": "GET",
        "path_template": "/x",
        "access": "read"
    });
    assert_eq!(
        admin(&h, Method::POST, "/api/api_calls", Some(call))
            .await
            .0,
        StatusCode::CREATED
    );
    let space_call = json!({
        "slug": "space-call",
        "scope": "space",
        "service": "mine",
        "method": "GET",
        "path_template": "/x",
        "access": "read"
    });
    let (status, body) = admin(&h, Method::POST, "/api/api_calls", Some(space_call)).await;
    assert!(status.is_client_error(), "{status}: {body:?}");
    let (status, body) = admin(
        &h,
        Method::POST,
        "/api/instances",
        Some(json!({"slug": "mine-inst", "service": "mine"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
    let script = json!({
        "slug": "space-script",
        "scope": "space",
        "source": "pub async fn main(args) { Ok(args) }",
        "instances": ["mine-inst"]
    });
    let (status, body) = admin(&h, Method::POST, "/api/scripts", Some(script)).await;
    assert!(status.is_client_error(), "{status}: {body:?}");
    h.db.teardown().await
}

#[tokio::test]
async fn me_reports_roles_and_raw_perms() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    let (_, cookie) = h
        .cookie_for(&["member", "approver", "endpoint.crm.call", "junk value"])
        .await?;
    let (status, me) = as_cookie(&h, &cookie, Method::GET, "/api/me", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["roles"], json!(["member", "approver"]));
    assert_eq!(
        me["perms"],
        json!(["member", "approver", "endpoint.crm.call", "junk value"])
    );
    h.db.teardown().await
}

#[tokio::test]
async fn tag_vocabulary_hides_tags_only_on_another_users_personal_objects() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    let (_, alice) = h.cookie_for(&["member"]).await?;
    let (_, bob) = h.cookie_for(&["member"]).await?;
    assert_eq!(
        post(
            &h,
            &alice,
            "/api/services",
            service("alice-svc", "personal")
        )
        .await
        .0,
        StatusCode::CREATED
    );
    let call = json!({
        "slug": "alice-call",
        "service": "alice-svc",
        "method": "GET",
        "path_template": "/x",
        "access": "read",
        "tags": ["alice-secret"]
    });
    let (status, body) = post(&h, &alice, "/api/api_calls", call).await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");

    let tags = |body: Value| body.as_array().cloned().unwrap_or_default();
    let (_, mine) = as_cookie(&h, &alice, Method::GET, "/api/tags", None).await;
    assert!(tags(mine).contains(&json!("alice-secret")));
    let (_, theirs) = as_cookie(&h, &bob, Method::GET, "/api/tags", None).await;
    assert!(!tags(theirs).contains(&json!("alice-secret")));
    let (_, all) = admin(&h, Method::GET, "/api/tags", None).await;
    assert!(
        tags(all).contains(&json!("alice-secret")),
        "admin reads all"
    );
    h.db.teardown().await
}
