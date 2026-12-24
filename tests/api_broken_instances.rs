//! Roadmap 2b decision: an admin deleting a space service detaches other users' personal
//! instances over it and leaves them *broken* instead of being blocked by them. A broken instance
//! reads back `broken: true`, a script's call to it fails `service_deleted`, its endpoint and
//! script stay editable, and its owner can delete it. Space instances keep blocking the delete.
//! Skipped without `TEST_DATABASE_URL`.

mod api_support;
mod common;
mod fixture;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use api_support::{Harness, admin, approve_all, setup};

async fn as_user(
    h: &Harness,
    cookie: &str,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    api_support::with_cookie(h, cookie, method, path, body).await
}

async fn space_service(h: &Harness, slug: &str) {
    let body = json!({
        "slug": slug,
        "scope": "space",
        "base_url": format!("https://{slug}.example.com/"),
        "origin_allowlist": [format!("https://{slug}.example.com")],
        "timeout_ms": 5000,
        "max_concurrency": 4,
        "max_response_bytes": 1_000_000
    });
    let (status, resp) = admin(h, Method::POST, "/api/services", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "seeding service: {resp:?}");
    approve_all(h).await;
}

#[tokio::test]
async fn deleting_a_space_service_leaves_a_members_instance_broken() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    space_service(&h, "svc-gone").await;
    let (_, alice) = h.cookie_for(&["member"]).await?;

    let source = r#"
        match api("gone-inst", "get-item", #{}).await { Ok(_) => (), Err(e) => e }
    "#;
    for (path, body) in [
        (
            "/api/instances",
            json!({"slug": "gone-inst", "service": "svc-gone"}),
        ),
        (
            "/api/scripts",
            json!({"slug": "gone-probe", "source": source, "instances": ["gone-inst"]}),
        ),
        (
            "/api/endpoints",
            json!({"slug": "gone-ep", "items": [{"instance": "gone-inst"}, {"script": "gone-probe"}]}),
        ),
    ] {
        let (status, resp) = as_user(&h, &alice, Method::POST, path, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{path}: {resp:?}");
    }

    // Alice's endpoint lists the instance, yet the admin's delete goes through — once approved.
    let (status, resp) = admin(&h, Method::DELETE, "/api/services/svc-gone", None).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{resp:?}");
    approve_all(&h).await;

    let (status, inst) = as_user(&h, &alice, Method::GET, "/api/instances/gone-inst", None).await;
    assert_eq!(status, StatusCode::OK, "{inst:?}");
    assert_eq!(inst["broken"], json!(true));
    assert_eq!(inst["service"], Value::Null);

    // The endpoint still resolves; the script's call fails typed, naming nothing internal.
    let (status, run) = as_user(
        &h,
        &alice,
        Method::POST,
        "/api/scripts/gone-probe/test",
        Some(json!({"args": {}, "endpoint": "gone-ep"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{run:?}");
    assert!(run["failure"].is_null(), "{run:?}");
    assert_eq!(run["value"]["kind"], json!("service_deleted"), "{run:?}");
    let message = run["value"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("gone-inst"), "{message}");
    assert!(!message.contains("svc-gone"), "{message}");

    // Cleanup: an edit of the endpoint still listing it validates, deleting the instance while
    // listed is refused, and once nothing lists it, it deletes.
    let (status, resp) = as_user(
        &h,
        &alice,
        Method::PUT,
        "/api/endpoints/gone-ep",
        Some(json!({"items": [{"instance": "gone-inst"}], "instructions": "x"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp:?}");
    let (status, resp) =
        as_user(&h, &alice, Method::DELETE, "/api/instances/gone-inst", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{resp:?}");
    for path in ["/api/endpoints/gone-ep", "/api/scripts/gone-probe"] {
        let (status, resp) = as_user(&h, &alice, Method::DELETE, path, None).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{path}: {resp:?}");
    }
    let (status, resp) =
        as_user(&h, &alice, Method::DELETE, "/api/instances/gone-inst", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{resp:?}");
    h.db.teardown().await
}

#[tokio::test]
async fn a_broken_instance_is_repaired_by_naming_a_service() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    space_service(&h, "svc-old").await;
    space_service(&h, "svc-new").await;
    let (_, alice) = h.cookie_for(&["member"]).await?;
    let (status, _) = as_user(
        &h,
        &alice,
        Method::POST,
        "/api/instances",
        Some(json!({"slug": "fix-inst", "service": "svc-old"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _) = admin(&h, Method::DELETE, "/api/services/svc-old", None).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    approve_all(&h).await;

    let (status, resp) = as_user(
        &h,
        &alice,
        Method::PUT,
        "/api/instances/fix-inst",
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a write needs a service: {resp:?}"
    );
    let (status, inst) = as_user(
        &h,
        &alice,
        Method::PUT,
        "/api/instances/fix-inst",
        Some(json!({"service": "svc-new"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{inst:?}");
    assert_eq!(inst["broken"], json!(false));
    assert_eq!(inst["service"], json!("svc-new"));
    h.db.teardown().await
}

#[tokio::test]
async fn a_space_instance_still_blocks_its_services_delete() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    space_service(&h, "svc-kept").await;
    let (status, _) = admin(
        &h,
        Method::POST,
        "/api/instances",
        Some(json!({"slug": "kept-inst", "scope": "space", "service": "svc-kept"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, resp) = admin(&h, Method::DELETE, "/api/services/svc-kept", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{resp:?}");
    assert!(resp.to_string().contains("kept-inst"), "{resp:?}");

    // Decided for 2c: an approved space instance keeps refusing it too; nothing cascades.
    approve_all(&h).await;
    let (status, resp) = admin(&h, Method::DELETE, "/api/services/svc-kept", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{resp:?}");
    assert!(resp.to_string().contains("kept-inst"), "{resp:?}");
    let (status, _) = admin(&h, Method::GET, "/api/instances/kept-inst", None).await;
    assert_eq!(status, StatusCode::OK);
    h.db.teardown().await
}
