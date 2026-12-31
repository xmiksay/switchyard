//! Issue #80: an open-valued facet's values across a whole list, with counts —
//! `GET /api/facets/{list}/{field}`, `GET /api/v1/facets/runs/{field}` and MCP `list.facets`.
//! Counted after visibility and every other filter, the facet's own left out; never a value only
//! another user's personal object carries.

use crate::{api_support, nested_support};

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use api_support::{Harness, admin, approve_all, as_cookie, bearer, setup};

fn service(slug: &str, space: bool) -> Value {
    let base = format!("https://{slug}.example.com");
    let mut body = json!({"slug": slug, "base_url": base, "origin_allowlist": [base],
        "timeout_ms": 5000, "max_concurrency": 2, "max_response_bytes": 10000});
    if space {
        body["scope"] = json!("space");
    }
    body
}

fn api_call(slug: &str, service: &str, method: &str, space: bool) -> Value {
    let mut body = json!({"slug": slug, "service": service, "method": method,
        "path_template": "/x", "access": "read"});
    if space {
        body["scope"] = json!("space");
    }
    body
}

async fn post(h: &Harness, cookie: &str, path: &str, body: Value) {
    let (status, out) = as_cookie(h, cookie, Method::POST, path, Some(body)).await;
    assert!(status.is_success(), "{path}: {status} {out:?}");
}

/// `(value, count)` pairs of a facet-values answer.
fn pairs(out: &Value) -> Vec<(String, u64)> {
    out["values"]
        .as_array()
        .unwrap_or_else(|| panic!("no values in {out:?}"))
        .iter()
        .map(|v| {
            let value = v["value"].as_str().unwrap_or_default().to_owned();
            (value, v["count"].as_u64().unwrap_or_default())
        })
        .collect()
}

fn p(v: &[(&str, u64)]) -> Vec<(String, u64)> {
    v.iter().map(|(s, n)| ((*s).to_owned(), *n)).collect()
}

/// Space: `shared` + `s-get`. Alice: `a-svc` + `a-get`, `a-post`. Bob: `b-svc` + `b-get`.
async fn world() -> Result<(Harness, String)> {
    let h = setup().await?;
    let (_, alice) = h.cookie_for(&["member"]).await?;
    let (_, bob) = h.cookie_for(&["member"]).await?;
    post(
        &h,
        &h.admin_cookie,
        "/api/services",
        service("shared", true),
    )
    .await;
    approve_all(&h).await;
    post(
        &h,
        &h.admin_cookie,
        "/api/api_calls",
        api_call("s-get", "shared", "GET", true),
    )
    .await;
    approve_all(&h).await;
    post(&h, &alice, "/api/services", service("a-svc", false)).await;
    post(
        &h,
        &alice,
        "/api/api_calls",
        api_call("a-get", "a-svc", "GET", false),
    )
    .await;
    post(
        &h,
        &alice,
        "/api/api_calls",
        api_call("a-post", "a-svc", "POST", false),
    )
    .await;
    post(&h, &bob, "/api/services", service("b-svc", false)).await;
    post(
        &h,
        &bob,
        "/api/api_calls",
        api_call("b-get", "b-svc", "DELETE", false),
    )
    .await;
    Ok((h, alice))
}

async fn facets(h: &Harness, cookie: &str, path: &str) -> (StatusCode, Value) {
    as_cookie(h, cookie, Method::GET, path, None).await
}

#[tokio::test]
async fn values_count_the_visible_rows_under_the_other_filters() -> Result<()> {
    let (h, alice) = world().await?;
    let (status, out) = facets(&h, &alice, "/api/facets/api_calls/service").await;
    assert_eq!(status, StatusCode::OK, "{out:?}");
    assert_eq!(out["field"], json!("service"));
    assert_eq!(out["truncated"], json!(false));
    // Most rows first; Bob's `b-svc` is his alone and never shows.
    assert_eq!(pairs(&out), p(&[("a-svc", 2), ("shared", 1)]));
    let (_, methods) = facets(&h, &alice, "/api/facets/api_calls/method").await;
    assert_eq!(pairs(&methods), p(&[("GET", 2), ("POST", 1)]), "no DELETE");

    // Every other filter applies; the facet's own does not.
    let (_, out) = facets(&h, &alice, "/api/facets/api_calls/service?method=POST").await;
    assert_eq!(pairs(&out), p(&[("a-svc", 1)]));
    let path = "/api/facets/api_calls/method?method=POST&scope=personal&offset=9&limit=1";
    let (_, out) = facets(&h, &alice, path).await;
    assert_eq!(pairs(&out), p(&[("GET", 1), ("POST", 1)]));
    let (_, out) = facets(&h, &alice, "/api/facets/api_calls/service?q=zzz").await;
    assert_eq!(pairs(&out), p(&[]));

    // An admin reads every user's personal objects, so Bob's shows to them.
    let (_, out) = admin(&h, Method::GET, "/api/facets/api_calls/service", None).await;
    assert!(pairs(&out).contains(&("b-svc".to_owned(), 1)), "{out:?}");
    h.db.teardown().await
}

#[tokio::test]
async fn refusals_follow_the_list_contract() -> Result<()> {
    let (h, alice) = world().await?;
    for (path, status, says) in [
        ("/api/facets/api_calls/access", 400, "service|method"),
        ("/api/facets/api_calls/bogus", 400, "service|method"),
        ("/api/facets/state/partition", 400, "namespace"),
        (
            "/api/facets/api_calls/service?scope=global",
            400,
            "space|personal",
        ),
        (
            "/api/facets/api_calls/service?nope=1",
            400,
            "unknown list parameter",
        ),
        ("/api/facets/state/namespace?partition=", 400, "partition"),
        ("/api/facets/services/slug", 404, "api_calls"),
    ] {
        let (got, out) = facets(&h, &alice, path).await;
        assert_eq!(got.as_u16(), status, "{path}: {out:?}");
        let error = out["error"].as_str().unwrap_or_default();
        assert!(error.contains(says), "{path}: {error}");
    }
    // Every list with an open-valued facet answers it.
    for path in [
        "/api/facets/agents/model",
        "/api/facets/instances/service",
        "/api/facets/instances/authorization",
        "/api/facets/schedules/timezone",
        "/api/facets/grants/client",
        "/api/facets/changes/author",
        "/api/facets/changes/plugin",
        "/api/facets/state/namespace",
        "/api/facets/runs/endpoint",
    ] {
        let (status, out) = admin(&h, Method::GET, path, None).await;
        assert_eq!(status, StatusCode::OK, "{path}: {out:?}");
        assert!(out["values"].is_array(), "{path}: {out:?}");
    }
    h.db.teardown().await
}

#[tokio::test]
async fn the_control_plane_answers_the_same_values() -> Result<()> {
    let (h, _) = world().await?;
    let (id, cookie) = h.cookie_for(&["member"]).await?;
    post(&h, &cookie, "/api/services", service("c-svc", false)).await;
    post(
        &h,
        &cookie,
        "/api/api_calls",
        api_call("c-get", "c-svc", "GET", false),
    )
    .await;
    let token = h
        .stores
        .service_token()
        .mint(id, "cp".to_owned(), None, Default::default(), true)
        .await?
        .plaintext;
    let call = |args: Value| {
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "list.facets", "arguments": args}})
    };
    let args = json!({"list": "api_calls", "field": "service", "method": ["GET"]});
    let (status, out) = bearer(&h, Method::POST, "/mcp", &token, Some(call(args))).await;
    assert_eq!(status, StatusCode::OK, "{out:?}");
    let text = out["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    let values: Value = serde_json::from_str(text)?;
    assert_eq!(pairs(&values), p(&[("c-svc", 1), ("shared", 1)]));
    for args in [
        json!({"list": "schedules", "field": "timezone"}),
        json!({"list": "api_calls", "field": "access"}),
    ] {
        let (_, out) = bearer(&h, Method::POST, "/mcp", &token, Some(call(args))).await;
        assert_eq!(out["result"]["isError"], json!(true), "{out:?}");
    }
    h.db.teardown().await
}

/// `POST /api/v1/{path}` as `token` to its end.
async fn run(w: &nested_support::World, token: &str, path: &str) -> Result<()> {
    let body = Some(json!({"id": "1"}));
    let (status, out) = w.json(Method::POST, path, Some(token), None, body).await;
    assert_eq!(status, StatusCode::OK, "{path}: {out:?}");
    let id = out["run_id"].as_str().unwrap_or_default().to_owned();
    w.wait_terminal(token, &id).await.map(|_| ())
}

async fn v1_get(w: &nested_support::World, token: &str, path: &str) -> (StatusCode, Value) {
    w.json(Method::GET, path, Some(token), None, None).await
}

#[tokio::test]
async fn the_run_log_groups_its_endpoints_in_sql() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    let (_, mine) = w.user_token(&["member", "endpoint.a.call"]).await?;
    let (_, theirs) = w.user_token(&["member", "endpoint.a.call"]).await?;
    for _ in 0..2 {
        run(&w, &mine, "/api/v1/a/fetch").await?;
    }
    run(&w, &theirs, "/api/v1/a/fetch").await?;
    // Each call on `a` runs a child on `b`; the other user's runs are not counted.
    let (status, out) = v1_get(&w, &mine, "/api/v1/facets/runs/endpoint").await;
    assert_eq!(status, StatusCode::OK, "{out:?}");
    assert_eq!(pairs(&out), p(&[("a", 2), ("b", 2)]));
    let (_, out) = v1_get(
        &w,
        &mine,
        "/api/v1/facets/runs/endpoint?endpoint=b&status=failed",
    )
    .await;
    assert_eq!(pairs(&out), p(&[]));
    for (path, status) in [
        ("/api/v1/facets/runs/status", StatusCode::BAD_REQUEST),
        ("/api/v1/facets/runs/endpoint?q=x", StatusCode::BAD_REQUEST),
        ("/api/v1/facets/agents/model", StatusCode::NOT_FOUND),
    ] {
        let (got, out) = v1_get(&w, &mine, path).await;
        assert_eq!(got, status, "{path}: {out:?}");
    }
    let (status, _) = w
        .json(
            Method::GET,
            "/api/v1/facets/runs/endpoint",
            None,
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    w.db.teardown().await
}
