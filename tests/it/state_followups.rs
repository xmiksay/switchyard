//! The #81 follow-ups (issue #86): a blank `partition` is refused on every route and tool (never
//! the space), `expected_version = 0` is for a set only, a key that never expires sorts last in
//! both orders, and the partition picker offers a pending endpoint's empty draft layer.

use crate::api_support;
use crate::cp_world::{call, token};
use crate::nested_support;
use crate::state_api::entry;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use api_support::{admin, setup, with_cookie};

const BLANK: &str = "/api/state/entry?partition=&namespace=ns&key=k";

#[tokio::test]
async fn an_empty_partition_is_refused_over_http_and_never_reads_the_space() -> Result<()> {
    let h = setup().await?;
    let at = entry("space", "ns", "k");
    let (status, _) = admin(&h, Method::PUT, &at, Some(json!({"value": 1}))).await;
    assert_eq!(status, StatusCode::OK);

    for (method, body) in [
        (Method::GET, None),
        (Method::PUT, Some(json!({"value": 2}))),
        (Method::PATCH, Some(json!({"ttl_ms": null}))),
        (Method::DELETE, None),
    ] {
        let (status, got) = admin(&h, method.clone(), BLANK, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{method}: {got:?}");
    }
    for list in [
        "/api/state?partition=",
        "/api/state?partition=space&partition=",
    ] {
        let (status, got) = admin(&h, Method::GET, list, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{list}: {got:?}");
        assert!(got["error"].to_string().contains("partition"), "{got:?}");
    }
    let (status, kept) = admin(&h, Method::GET, &at, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(kept["value"], json!(1), "the space entry is untouched");
    let (status, _) = admin(&h, Method::GET, "/api/state", None).await;
    assert_eq!(status, StatusCode::OK, "an absent partition is the space");
    h.db.teardown().await
}

#[tokio::test]
async fn an_empty_or_null_partition_is_invalid_arguments_over_mcp() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    let (_, admin) = token(&w, &["member", "admin"]).await?;
    let (err, set) = call(
        &w,
        &admin,
        "state.set",
        json!({"namespace": "ns", "key": "k", "value": 1}),
    )
    .await;
    assert!(!err, "{set}");

    for blank in [json!(""), json!(null)] {
        let addr = |extra: Value| {
            let mut a = json!({"partition": blank.clone(), "namespace": "ns", "key": "k"});
            if let (Some(a), Value::Object(e)) = (a.as_object_mut(), extra) {
                a.extend(e);
            }
            a
        };
        for (tool, args) in [
            ("state.get", addr(json!({}))),
            ("state.set", addr(json!({"value": 2}))),
            ("state.ttl", addr(json!({"ttl_ms": null}))),
            ("state.delete", addr(json!({}))),
            ("state.list", json!({"partition": blank.clone()})),
        ] {
            let (err, refused) = call(&w, &admin, tool, args).await;
            assert!(
                err && refused.to_string().contains("invalid arguments")
                    && refused.to_string().contains("partition"),
                "{tool} {blank}: {refused}"
            );
        }
    }
    let (err, got) = call(
        &w,
        &admin,
        "state.get",
        json!({"namespace": "ns", "key": "k"}),
    )
    .await;
    assert!(!err && got.to_string().contains("\"value\":1"), "{got}");
    w.db.teardown().await
}

#[tokio::test]
async fn expected_version_zero_is_for_a_set_only() -> Result<()> {
    let h = setup().await?;
    let at = entry("space", "ns", "k");
    let create = Some(json!({"value": 1, "expected_version": 0}));
    let (status, made) = admin(&h, Method::PUT, &at, create.clone()).await;
    assert_eq!(status, StatusCode::OK, "0 creates: {made:?}");
    let (status, _) = admin(&h, Method::PUT, &at, create).await;
    assert_eq!(status, StatusCode::CONFLICT, "0 only if absent");

    let zero = Some(json!({"ttl_ms": 60_000, "expected_version": 0}));
    let (status, got) = admin(&h, Method::PATCH, &at, zero).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{got:?}");
    assert!(got.to_string().contains("expected_version"), "{got:?}");
    let (status, kept) = admin(&h, Method::GET, &at, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        kept["version"], made["version"],
        "a refused re-time changes nothing"
    );
    assert_eq!(kept["expires_at"], Value::Null);

    let w = nested_support::world(&[]).await?;
    let (_, token) = token(&w, &["member", "admin"]).await?;
    let set = json!({"namespace": "ns", "key": "k", "value": 1, "expected_version": 0});
    let (err, got) = call(&w, &token, "state.set", set).await;
    assert!(!err, "0 creates over MCP too: {got}");
    for (tool, args) in [
        (
            "state.ttl",
            json!({"namespace": "ns", "key": "k", "ttl_ms": null, "expected_version": 0}),
        ),
        (
            "state.delete",
            json!({"namespace": "ns", "key": "k", "expected_version": 0}),
        ),
    ] {
        let (err, refused) = call(&w, &token, tool, args).await;
        assert!(
            err && refused.to_string().contains("expected_version"),
            "{tool}: {refused}"
        );
    }
    w.db.teardown().await?;
    h.db.teardown().await
}

#[tokio::test]
async fn a_key_that_never_expires_sorts_last_in_both_orders() -> Result<()> {
    let h = setup().await?;
    for (key, ttl) in [
        ("never", Value::Null),
        ("later", json!(7_200_000)),
        ("soon", json!(3_600_000)),
    ] {
        let body = Some(json!({"value": 1, "ttl_ms": ttl}));
        let (status, _) = admin(&h, Method::PUT, &entry("space", "ns", key), body).await;
        assert_eq!(status, StatusCode::OK);
    }
    for (order, want) in [
        ("asc", ["soon", "later", "never"]),
        ("desc", ["later", "soon", "never"]),
    ] {
        let url = format!("/api/state?sort=expires_at&order={order}");
        let (status, page) = admin(&h, Method::GET, &url, None).await;
        assert_eq!(status, StatusCode::OK, "{page:?}");
        let got: Vec<&str> = page["items"]
            .as_array()
            .context("items")?
            .iter()
            .filter_map(|i| i["key"].as_str())
            .collect();
        assert_eq!(got, want, "{order}");
    }
    h.db.teardown().await
}

#[tokio::test]
async fn the_picker_offers_a_pending_endpoints_empty_layer_to_its_author_and_admin() -> Result<()> {
    let h = setup().await?;
    let (_, drafter) = h.cookie_for(&["member", "editor"]).await?;
    let (_, other) = h.cookie_for(&["member", "editor"]).await?;
    let ep = json!({"slug": "picker-ep", "scope": "space", "items": []});
    let (status, made) = with_cookie(&h, &drafter, Method::POST, "/api/endpoints", Some(ep)).await;
    assert!(status.is_success(), "{made:?}");

    let layer_of = |parts: &Value| {
        parts["partitions"]
            .as_array()
            .and_then(|ps| ps.iter().find(|p| p["slug"] == json!("picker-ep")))
            .cloned()
    };
    for cookie in [&drafter, &h.admin_cookie] {
        let (status, parts) =
            with_cookie(&h, cookie, Method::GET, "/api/state/partitions", None).await;
        assert_eq!(status, StatusCode::OK, "{parts:?}");
        let layer = layer_of(&parts).with_context(|| format!("no endpoint layer: {parts:?}"))?;
        assert_eq!(layer["kind"], "draft");
        assert_eq!(layer["object_kind"], "endpoint");
        assert_eq!(layer["keys"], 0, "empty, still offered");
        assert_eq!(layer["writable"], true);
    }
    let (_, parts) = with_cookie(&h, &other, Method::GET, "/api/state/partitions", None).await;
    assert!(
        layer_of(&parts).is_none(),
        "another editor's layer: {parts:?}"
    );
    h.db.teardown().await
}
