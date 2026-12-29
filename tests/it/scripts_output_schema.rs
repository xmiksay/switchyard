//! A script's `output_schema` (Fáze 10, mandatory since Fáze 11) — checked on save, validated
//! against the value at the end of a run (`output_schema_violation`), and offered as MCP
//! `outputSchema` with `structuredContent` when it is an object schema. `{}` accepts any value.

use crate::api_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use api_support::{Harness, admin, bearer, setup};

fn schema() -> Value {
    json!({"type": "object", "required": ["a"], "properties": {"a": {"type": "integer"}}})
}

async fn script(h: &Harness, slug: &str, source: &str, output_schema: Value) {
    let body = json!({"slug": slug, "source": source, "params": [], "instances": [],
                      "budgets": {}, "tags": [], "output_schema": output_schema,
                      "access": "read"});
    let (status, resp) = admin(h, Method::POST, "/api/scripts", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{resp:?}");
}

async fn seed(h: &Harness) {
    script(h, "good", "#{\"a\": 1}", schema()).await;
    script(h, "bad", "#{\"a\": \"x\"}", schema()).await;
    script(h, "free", "#{\"a\": \"x\"}", json!({})).await;
    let (status, resp) = admin(
        h,
        Method::POST,
        "/api/endpoints",
        Some(json!({"slug": "ep", "items": [{"script": "good"}, {"script": "bad"}, {"script": "free"}],
                    "write_ceiling": "read", "budgets": {}, "enabled": true})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{resp:?}");
}

async fn test_run(h: &Harness, slug: &str) -> Value {
    let (status, body) = admin(
        h,
        Method::POST,
        &format!("/api/scripts/{slug}/test"),
        Some(json!({"args": {}, "endpoint": "ep"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    body
}

#[tokio::test]
async fn a_conforming_value_passes_and_a_violation_fails_the_run() -> Result<()> {
    let h = setup().await?;
    seed(&h).await;

    let good = test_run(&h, "good").await;
    assert_eq!(good["outcome"], json!("ok"), "{good:?}");
    assert_eq!(good["value"], json!({"a": 1}));

    let bad = test_run(&h, "bad").await;
    assert_eq!(bad["outcome"], json!("error"), "{bad:?}");
    assert!(bad["value"].is_null());
    let message = bad["failure"]["message"].as_str().unwrap_or_default();
    assert!(message.starts_with("output_schema_violation"), "{bad:?}");

    // Without a schema the same value is fine — nothing changes for older scripts.
    let free = test_run(&h, "free").await;
    assert_eq!(free["outcome"], json!("ok"), "{free:?}");
    h.db.teardown().await
}

#[tokio::test]
async fn mcp_offers_the_schema_and_structured_content() -> Result<()> {
    let h = setup().await?;
    seed(&h).await;
    let minted = h
        .stores
        .service_token()
        .mint(
            h.admin_id,
            "p10".to_owned(),
            None,
            Default::default(),
            false,
        )
        .await?;
    let rpc = |method: &'static str, params: Value| {
        let token = minted.plaintext.clone();
        let h = &h;
        async move {
            let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
            let (status, resp) = bearer(h, Method::POST, "/mcp/ep", &token, Some(body)).await;
            assert_eq!(status, StatusCode::OK, "{resp:?}");
            resp
        }
    };
    let listed = rpc("tools/list", json!({})).await;
    let tools = listed["result"]["tools"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let find = |name: &str| tools.iter().find(|t| t["name"] == name).cloned();
    assert_eq!(
        find("good").map(|t| t["outputSchema"].clone()),
        Some(schema())
    );
    assert!(find("free").is_some_and(|t| t.get("outputSchema").is_none()));

    let called = rpc("tools/call", json!({"name": "good", "arguments": {}})).await;
    assert_eq!(
        called["result"]["structuredContent"],
        json!({"a": 1}),
        "{called:?}"
    );
    let failed = rpc("tools/call", json!({"name": "bad", "arguments": {}})).await;
    assert_eq!(failed["result"]["isError"], json!(true), "{failed:?}");
    h.db.teardown().await
}

#[tokio::test]
async fn an_invalid_schema_is_refused_on_save() -> Result<()> {
    let h = setup().await?;
    let (status, resp) = admin(
        &h,
        Method::POST,
        "/api/scripts",
        Some(
            json!({"slug": "x", "source": "1", "params": [], "instances": [], "budgets": {},
                    "tags": [], "output_schema": {"type": "nonsense"}}),
        ),
    )
    .await;
    assert!(status.is_client_error(), "{status} {resp:?}");
    assert!(resp.to_string().contains("output_schema"), "{resp:?}");
    h.db.teardown().await
}

#[tokio::test]
async fn a_script_without_a_schema_is_refused_on_save() -> Result<()> {
    let h = setup().await?;
    let (status, resp) = admin(
        &h,
        Method::POST,
        "/api/scripts",
        Some(
            json!({"slug": "x", "source": "1", "params": [], "instances": [], "budgets": {},
                    "tags": []}),
        ),
    )
    .await;
    assert!(status.is_client_error(), "{status} {resp:?}");
    h.db.teardown().await
}
