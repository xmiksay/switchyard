//! A non-string value in a definition's `env` or a skill's `files` (YAML's unquoted `VERSION: 2`)
//! is refused with a `4xx` whose JSON `error` names the key and says to quote it — never
//! coerced, never serde's bare "invalid type".

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::api_support::{admin, setup};

fn error_of(body: &Value) -> &str {
    body["error"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn a_number_in_a_string_map_is_a_clear_refusal() -> Result<()> {
    let h = setup().await?;

    let agent = json!({
        "slug": "numbered",
        "model": "claude-fake",
        "max_budget_usd": 1.0,
        "output_schema": {},
        "runner": {"labels": ["test"]},
        "max_duration_ms": 1000,
        "queue_ttl_ms": 1000,
        "setup": [{"run": {"script": ["true"], "env": {"VERSION": 2}, "max_duration_ms": 1000}}],
    });
    let (status, body) = admin(&h, Method::POST, "/api/agents", Some(agent)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body:?}");
    assert!(
        error_of(&body).contains(r#"env.VERSION must be a string — quote it: "2""#),
        "{body:?}"
    );

    let skill =
        json!({"slug": "numbered", "description": "d", "body": "b", "files": {"v.txt": true}});
    let (status, body) = admin(&h, Method::POST, "/api/skills", Some(skill)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body:?}");
    assert!(
        error_of(&body).contains(r#"files.v.txt must be a string — quote it: "true""#),
        "{body:?}"
    );

    let command = json!({
        "slug": "numbered",
        "script": ["true"],
        "env": {"PORT": 8080},
        "output_schema": {},
        "runner": {"labels": ["test"]},
        "max_duration_ms": 1000,
        "queue_ttl_ms": 1000,
    });
    let (status, body) = admin(&h, Method::POST, "/api/commands", Some(command)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body:?}");
    assert!(
        error_of(&body).contains(r#"env.PORT must be a string — quote it: "8080""#),
        "{body:?}"
    );
    h.db.teardown().await
}
