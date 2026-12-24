//! `/api/external_apps`, `/api/authorizations`, `/api/instances` (roadmap 2b): write-only
//! credentials, session-only writes (I5), and the scope rules — a personal instance over a space
//! authorization is refused, another user's authorization is "not found", a personal instance
//! over a space service with its own authorization is fine, the space never uses anything
//! personal, and an instance an endpoint lists cannot be deleted.

mod api_support;
mod common;
mod fixture;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use api_support::{Harness, admin, approve_all, bearer, setup};

async fn as_cookie(
    h: &Harness,
    cookie: &str,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    api_support::with_cookie(h, cookie, method, path, body).await
}

async fn service(h: &Harness, slug: &str, scope: &str) {
    let body = json!({
        "slug": slug,
        "scope": scope,
        "base_url": format!("https://{slug}.example.com/"),
        "origin_allowlist": [format!("https://{slug}.example.com")],
        "timeout_ms": 5000,
        "max_concurrency": 4,
        "max_response_bytes": 1_000_000
    });
    let (status, resp) = admin(h, Method::POST, "/api/services", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "seeding service: {resp:?}");
    if scope == "space" {
        approve_all(h).await;
    }
}

#[tokio::test]
async fn a_token_credential_is_write_only_and_session_only() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    let body = json!({"slug": "tok-a", "kind": "token", "credential": "s3cr3t-value"});
    let (status, _) = bearer(
        &h,
        Method::POST,
        "/api/authorizations",
        &h.mcp_token,
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "a bearer token never writes one (I5)"
    );

    let (status, created) = admin(&h, Method::POST, "/api/authorizations", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{created:?}");
    assert_eq!(created["has_credential"], json!(true));
    assert_eq!(created["status"], json!("active"));
    assert!(!created.to_string().contains("s3cr3t-value"));

    // An update without a credential keeps it; nothing ever echoes it.
    let (status, updated) = admin(
        &h,
        Method::PUT,
        "/api/authorizations/tok-a",
        Some(json!({"kind": "token", "header_name": "X-Key", "value_template": "{token}"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated:?}");
    assert_eq!(updated["has_credential"], json!(true));
    let (_, listed) = admin(&h, Method::GET, "/api/authorizations", None).await;
    assert!(!listed.to_string().contains("s3cr3t-value"));

    // Sealed at rest, never plaintext.
    let raw: Option<String> = sea_orm::ConnectionTrait::query_one(
        &h.db.conn,
        sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT credential::text AS c FROM authorizations WHERE slug = 'tok-a'".to_owned(),
        ),
    )
    .await?
    .and_then(|r| r.try_get::<String>("", "c").ok());
    let raw = raw.expect("row present");
    assert!(
        !raw.contains("s3cr3t-value") && raw.contains("\"kid\""),
        "{raw}"
    );

    // Revoked is final and reported.
    let (status, revoked) = admin(&h, Method::POST, "/api/authorizations/tok-a/revoke", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(revoked["status"], json!("revoked"));
    let (status, edited) = admin(
        &h,
        Method::PUT,
        "/api/authorizations/tok-a",
        Some(json!({"kind": "token", "header_name": "X-Key", "value_template": "{token}"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{edited:?}");
    assert_eq!(edited["status"], json!("revoked"), "an edit never revives");

    h.db.teardown().await
}

#[tokio::test]
async fn reserved_kinds_and_a_delegated_app_other_than_login_are_refused() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    for body in [
        json!({"slug": "oa", "kind": "oauth"}),
        json!({"slug": "rl", "kind": "runner_login"}),
        json!({"slug": "dl", "kind": "delegated"}),
        json!({"slug": "dx", "kind": "delegated", "flow": "obo", "app": "someone-else"}),
        json!({"slug": "tf", "kind": "token", "flow": "obo"}),
    ] {
        let (status, resp) =
            admin(&h, Method::POST, "/api/authorizations", Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {resp:?}");
    }
    let (status, resp) = admin(
        &h,
        Method::POST,
        "/api/authorizations",
        Some(json!({"slug": "obo-mine", "kind": "delegated", "flow": "obo"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "a personal delegated authorization (O2): {resp:?}"
    );
    assert_eq!(resp["app"], json!("login"));

    // `login` is the built-in app's reserved slug.
    let (status, _) = admin(
        &h,
        Method::POST,
        "/api/external_apps",
        Some(json!({"slug": "login", "issuer": "https://idp.example.com", "client_id": "x"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // Federated client auth is space-only.
    let (status, _) = admin(
        &h,
        Method::POST,
        "/api/external_apps",
        Some(json!({"slug": "fed", "issuer": "https://idp.example.com", "client_id": "x", "client_auth": "federated"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, app) = admin(
        &h,
        Method::POST,
        "/api/external_apps",
        Some(json!({"slug": "crm-app", "issuer": "https://idp.example.com", "client_id": "x", "client_secret": "app-secret-1"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{app:?}");
    assert_eq!(app["has_client_secret"], json!(true));
    assert!(!app.to_string().contains("app-secret-1"));
    h.db.teardown().await
}

#[tokio::test]
async fn a_personal_instance_never_uses_a_space_or_foreign_authorization() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    service(&h, "svc-space", "space").await;
    // Space authorizations of every kind, made by the admin.
    for body in [
        json!({"slug": "space-tok", "scope": "space", "kind": "token", "credential": "x"}),
        json!({"slug": "space-obo", "scope": "space", "kind": "delegated", "flow": "obo"}),
    ] {
        let (status, resp) = admin(&h, Method::POST, "/api/authorizations", Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{resp:?}");
    }
    let (status, _) = admin(
        &h,
        Method::POST,
        "/api/external_apps",
        Some(json!({"slug": "space-app", "scope": "space", "issuer": "https://idp.example.com", "client_id": "x"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, resp) = admin(
        &h,
        Method::POST,
        "/api/authorizations",
        Some(json!({"slug": "space-cc", "scope": "space", "kind": "app", "app": "space-app"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{resp:?}");
    approve_all(&h).await;

    let (alice, alice_cookie) = h.cookie_for(&["member"]).await?;
    let (_bob, bob_cookie) = h.cookie_for(&["member"]).await?;
    let _ = alice;
    for auth in ["space-tok", "space-obo", "space-cc"] {
        let (status, resp) = as_cookie(
            &h,
            &alice_cookie,
            Method::POST,
            "/api/instances",
            Some(json!({"slug": format!("alice-{auth}"), "service": "svc-space", "authorization": auth})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{auth}: {resp:?}");
    }
    // Nor may a member write a space authorization at all.
    let (status, _) = as_cookie(
        &h,
        &alice_cookie,
        Method::POST,
        "/api/authorizations",
        Some(json!({"slug": "alice-space", "scope": "space", "kind": "token"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // A personal app authorization over the space's external app is refused too.
    let (status, _) = as_cookie(
        &h,
        &alice_cookie,
        Method::POST,
        "/api/authorizations",
        Some(json!({"slug": "alice-cc", "kind": "app", "app": "space-app"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Bob's own authorization is invisible to Alice: exactly "not found".
    let (status, _) = as_cookie(
        &h,
        &bob_cookie,
        Method::POST,
        "/api/authorizations",
        Some(json!({"slug": "bob-tok", "kind": "token", "credential": "b"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _) = as_cookie(
        &h,
        &alice_cookie,
        Method::POST,
        "/api/instances",
        Some(json!({"slug": "alice-bob", "service": "svc-space", "authorization": "bob-tok"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Alice's own authorization over the space service is fine (identity §1, path 3).
    let (status, _) = as_cookie(
        &h,
        &alice_cookie,
        Method::POST,
        "/api/authorizations",
        Some(json!({"slug": "alice-tok", "kind": "token", "credential": "a"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, resp) = as_cookie(
        &h,
        &alice_cookie,
        Method::POST,
        "/api/instances",
        Some(json!({"slug": "alice-crm", "service": "svc-space", "authorization": "alice-tok"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{resp:?}");
    assert_eq!(resp["bound_origin"], json!("https://svc-space.example.com"));
    h.db.teardown().await
}

#[tokio::test]
async fn the_space_never_uses_anything_personal_and_a_listed_instance_stays() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    service(&h, "svc-mine", "personal").await;
    service(&h, "svc-shared", "space").await;
    let (status, _) = admin(
        &h,
        Method::POST,
        "/api/authorizations",
        Some(json!({"slug": "my-tok", "kind": "token"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // A space instance over a personal service, or with a personal authorization: refused.
    for body in [
        json!({"slug": "space-over-mine", "scope": "space", "service": "svc-mine"}),
        json!({"slug": "space-my-tok", "scope": "space", "service": "svc-shared", "authorization": "my-tok"}),
    ] {
        let (status, resp) = admin(&h, Method::POST, "/api/instances", Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {resp:?}");
    }

    // A space endpoint or script naming a personal instance: refused.
    let (status, _) = admin(
        &h,
        Method::POST,
        "/api/instances",
        Some(json!({"slug": "mine-inst", "service": "svc-mine"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, resp) = admin(
        &h,
        Method::POST,
        "/api/endpoints",
        Some(json!({"slug": "space-ep", "scope": "space", "items": [{"instance": "mine-inst"}]})),
    )
    .await;
    assert!(status.is_client_error(), "{resp:?}");
    let (status, resp) = admin(
        &h,
        Method::POST,
        "/api/scripts",
        Some(json!({"slug": "space-script", "scope": "space", "source": "()", "instances": ["mine-inst"]})),
    )
    .await;
    assert!(status.is_client_error(), "{resp:?}");

    // An instance an endpoint lists cannot be deleted; the endpoint keeps it.
    let (status, resp) = admin(
        &h,
        Method::POST,
        "/api/endpoints",
        Some(json!({"slug": "mine-ep", "items": [{"instance": "mine-inst"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{resp:?}");
    let (status, resp) = admin(&h, Method::DELETE, "/api/instances/mine-inst", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{resp:?}");
    assert!(resp.to_string().contains("mine-ep"), "{resp:?}");
    // …and an authorization an instance uses cannot be deleted either.
    let (status, _) = admin(
        &h,
        Method::PUT,
        "/api/instances/mine-inst",
        Some(json!({"service": "svc-mine", "authorization": "my-tok"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, resp) = admin(&h, Method::DELETE, "/api/authorizations/my-tok", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{resp:?}");
    h.db.teardown().await
}
