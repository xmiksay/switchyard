//! `/api/auth_providers` refuses a `credential_env_key` outside `SY_CRED_*`. The server reads
//! whatever variable the key names at send time and puts it in a header bound for an origin the
//! provider's owner controls, so a key like `DATABASE_URL` would exfiltrate a server secret.

mod api_support;
mod common;
mod fixture;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use api_support::{admin, setup};

async fn seed_service(h: &api_support::Harness, slug: &str) {
    // An env-key credential is space-only, and the harness user is an admin.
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
}

fn provider(service: &str, env_key: &str) -> Value {
    json!({
        "slug": "provider-env-key",
        "service": service,
        "kind": "static_header",
        "credential_env_key": env_key,
        "header_name": "Authorization",
        "value_template": "Bearer {token}",
        "bound_origin": format!("https://{service}.example.com")
    })
}

fn mentions_prefix(body: &Value) -> bool {
    body["errors"].as_array().is_some_and(|errors| {
        errors
            .iter()
            .any(|e| e.as_str().is_some_and(|s| s.contains("SY_CRED_")))
    })
}

#[tokio::test]
async fn a_server_env_var_cannot_be_named_as_a_credential() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    seed_service(&h, "svc-env-key").await;

    for key in ["DATABASE_URL", "SY_OIDC_CLIENT_SECRET"] {
        let (status, body) = admin(
            &h,
            Method::POST,
            "/api/auth_providers",
            Some(provider("svc-env-key", key)),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{key}: {body:?}");
        assert!(mentions_prefix(&body), "{key}: {body:?}");
    }

    let (status, body) = admin(
        &h,
        Method::POST,
        "/api/auth_providers",
        Some(provider("svc-env-key", "SY_CRED_ENV_KEY_TEST")),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body:?}");

    // The update route runs the same check.
    let (status, body) = admin(
        &h,
        Method::PUT,
        "/api/auth_providers/provider-env-key",
        Some(provider("svc-env-key", "DATABASE_URL")),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body:?}");
    assert!(mentions_prefix(&body), "body: {body:?}");

    h.db.teardown().await
}

/// identity §3: a user never uses a process-wide credential — a personal provider must store
/// its own value.
#[tokio::test]
async fn a_personal_provider_cannot_name_an_env_var() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    let body = json!({
        "slug": "svc-personal",
        "base_url": "https://svc-personal.example.com/",
        "origin_allowlist": ["https://svc-personal.example.com"],
        "timeout_ms": 5000,
        "max_concurrency": 4,
        "max_response_bytes": 1_000_000
    });
    let (status, resp) = admin(&h, Method::POST, "/api/services", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{resp:?}");
    let (status, body) = admin(
        &h,
        Method::POST,
        "/api/auth_providers",
        Some(provider("svc-personal", "SY_CRED_ENV_KEY_TEST")),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body:?}");
    assert!(
        body.to_string().contains("space providers only"),
        "{body:?}"
    );
    h.db.teardown().await
}
