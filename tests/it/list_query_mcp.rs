//! Issue #64 over the MCP control plane: every `*.list` tool takes `/api`'s filter, sort and
//! paging as JSON arguments (`tag` a string or an array), documents them in its `inputSchema`,
//! answers the same `{items, total, offset, limit}` and refuses a bad argument as a tool error.

use crate::api_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use api_support::{Harness, admin, approve_all, as_cookie, bearer, setup};

/// A `control_plane` token for a fresh member.
async fn control_token(h: &Harness) -> Result<(String, String)> {
    let (id, cookie) = h.cookie_for(&["member"]).await?;
    let minted = h
        .stores
        .service_token()
        .mint(id, "cp".to_owned(), None, Default::default(), true)
        .await?;
    Ok((minted.plaintext, cookie))
}

async fn rpc(h: &Harness, token: &str, method: &str, params: Value) -> Value {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let (status, out) = bearer(h, Method::POST, "/mcp", token, Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{out:?}");
    out
}

/// `(isError, the tool's JSON)`.
async fn call(h: &Harness, token: &str, tool: &str, args: Value) -> (bool, Value) {
    let raw = rpc(
        h,
        token,
        "tools/call",
        json!({"name": tool, "arguments": args}),
    )
    .await;
    let text = raw["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    let value = serde_json::from_str(text).unwrap_or_else(|_| json!(text));
    (raw["result"]["isError"] == json!(true), value)
}

fn service(slug: &str) -> Value {
    let base = format!("https://{slug}.example.com");
    json!({"slug": slug, "base_url": base, "origin_allowlist": [base],
        "timeout_ms": 5000, "max_concurrency": 2, "max_response_bytes": 10000})
}

#[tokio::test]
async fn list_tools_take_the_api_contract() -> Result<()> {
    let h = setup().await?;
    let (token, cookie) = control_token(&h).await?;
    let (_, other) = h.cookie_for(&["member"]).await?;
    admin(&h, Method::POST, "/api/tags", Some(json!({"slug": "crm"}))).await;
    for (who, slug) in [(&cookie, "mine-a"), (&cookie, "mine-b"), (&other, "theirs")] {
        let (status, _) =
            as_cookie(&h, who, Method::POST, "/api/services", Some(service(slug))).await;
        assert_eq!(status, StatusCode::CREATED);
    }
    for (who, slug) in [(&cookie, "mine-b"), (&other, "theirs")] {
        let path = format!("/api/object_tags/service/{slug}");
        as_cookie(&h, who, Method::PUT, &path, Some(json!({"tags": ["crm"]}))).await;
    }
    approve_all(&h).await;

    let (err, page) = call(&h, &token, "service.list", json!({})).await;
    assert!(!err, "{page:?}");
    assert_eq!(page["total"], json!(2));
    assert_eq!(
        (page["offset"].clone(), page["limit"].clone()),
        (json!(0), json!(50))
    );

    let (_, page) = call(&h, &token, "service.list", json!({"tag": "crm"})).await;
    assert_eq!(
        page["total"],
        json!(1),
        "another user's tagged service stays out: {page:?}"
    );
    assert_eq!(page["items"][0]["slug"], json!("mine-b"));
    assert_eq!(page["items"][0]["tags"], json!(["crm"]));
    let args = json!({"tag": ["crm", "nope"], "tag_mode": "all"});
    assert_eq!(
        call(&h, &token, "service.list", args).await.1["total"],
        json!(0)
    );
    let args = json!({"q": "MINE", "sort": "slug", "order": "desc", "limit": 1, "offset": 0});
    let (_, page) = call(&h, &token, "service.list", args).await;
    assert_eq!(
        (page["total"].clone(), page["items"][0]["slug"].clone()),
        (json!(2), json!("mine-b"))
    );
    let (_, page) = call(&h, &token, "service.list", json!({"scope": "space"})).await;
    assert_eq!(page["total"], json!(0));

    let (err, body) = call(&h, &token, "service.list", json!({"sort": "base_url"})).await;
    assert!(err && body.to_string().contains("slug|scope"), "{body:?}");
    let (err, body) = call(&h, &token, "endpoint.list", json!({"ceiling": "admin"})).await;
    assert!(err && body.to_string().contains("read|write"), "{body:?}");
    let (err, _) = call(&h, &token, "run.list", json!({"q": "x"})).await;
    assert!(err);

    for tool in [
        "service.list",
        "api_call.list",
        "instance.list",
        "authorization.list",
        "script.list",
        "command.list",
        "endpoint.list",
        "agent.list",
        "skill.list",
        "tag.list",
        "var.list",
        "state.list",
        "run.list",
    ] {
        let (err, page) = call(&h, &token, tool, json!({"limit": 5})).await;
        assert!(!err, "{tool}: {page:?}");
        assert!(
            page["items"].is_array() && page["total"].is_u64(),
            "{tool}: {page:?}"
        );
        assert_eq!(page["limit"], json!(5), "{tool}");
    }
    h.db.teardown().await
}

#[tokio::test]
async fn list_input_schemas_document_the_contract() -> Result<()> {
    let h = setup().await?;
    let (token, _) = control_token(&h).await?;
    let tools = rpc(&h, &token, "tools/list", json!({})).await;
    let tools = tools["result"]["tools"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let schema = |name: &str| {
        tools
            .iter()
            .find(|t| t["name"] == json!(name))
            .map(|t| t["inputSchema"]["properties"].clone())
            .unwrap_or_else(|| panic!("no {name}"))
    };
    let services = schema("service.list");
    for key in [
        "q", "tag", "tag_mode", "scope", "version", "sort", "order", "offset", "limit",
    ] {
        assert!(
            services.get(key).is_some(),
            "service.list lacks {key}: {services:?}"
        );
    }
    assert_eq!(services["sort"]["enum"], json!(["slug", "scope"]));
    let api_calls = schema("api_call.list");
    assert!(api_calls.get("method").is_some() && api_calls.get("access").is_some());
    let runs = schema("run.list");
    assert!(runs.get("q").is_none() && runs.get("tag").is_none());
    assert!(runs["status"].to_string().contains("dispatched"));
    assert!(schema("tag.list").get("tag").is_none());
    assert_eq!(schema("state.list")["partition"]["type"], json!("string"));
    h.db.teardown().await
}
