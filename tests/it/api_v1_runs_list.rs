//! Issue #79: `GET /api/v1/runs` under the list contract (#64) — visibility before the page and
//! the total, a token restricted to some endpoints, a space token's own runs, and the
//! contract's `400`s.

use crate::nested_support;

use std::collections::BTreeSet;

use anyhow::Result;
use axum::http::{Method, StatusCode, header};
use serde_json::{Value, json};

use nested_support::{World, slug, world};

/// `GET /api/v1/runs?{query}` as `token`.
async fn list(w: &World, token: &str, query: &str) -> (StatusCode, Value) {
    w.json(
        Method::GET,
        &format!("/api/v1/runs?{query}"),
        Some(token),
        None,
        None,
    )
    .await
}

fn ids(page: &Value) -> BTreeSet<String> {
    page["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r["run_id"].as_str().map(str::to_owned))
        .collect()
}

/// Runs `{endpoint}/{tool}` to its end as `token`; its run id and its children's.
async fn run(w: &World, token: &str, path: &str) -> Result<(String, BTreeSet<String>)> {
    let (status, body) = w
        .json(
            Method::POST,
            path,
            Some(token),
            None,
            Some(json!({"id": "1"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{path}: {body:?}");
    let id = body["run_id"].as_str().unwrap_or_default().to_owned();
    let detail = w.wait_terminal(token, &id).await?;
    let children = detail["children"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["id"].as_str().map(str::to_owned))
        .collect();
    Ok((id, children))
}

#[tokio::test]
async fn visibility_applies_before_the_page_and_the_total() -> Result<()> {
    let w = world(&[]).await?;
    let (_, mine) = w.user_token(&["member", "endpoint.a.call"]).await?;
    let (_, theirs) = w.user_token(&["member", "endpoint.a.call"]).await?;
    let mut own = BTreeSet::new();
    for _ in 0..3 {
        let (id, children) = run(&w, &mine, "/api/v1/a/fetch").await?;
        assert_eq!(children.len(), 1, "a nested tool runs a child on b");
        own.insert(id);
        own.extend(children);
    }
    let (foreign, foreign_children) = run(&w, &theirs, "/api/v1/a/fetch").await?;

    let (status, page) = list(&w, &mine, "").await;
    assert_eq!(status, StatusCode::OK, "{page:?}");
    assert_eq!(ids(&page), own, "exactly the caller's runs");
    assert_eq!(page["total"], json!(own.len()));
    assert_eq!(
        (page["offset"].clone(), page["limit"].clone()),
        (json!(0), json!(50))
    );
    let first = &page["items"][0];
    for key in [
        "run_id",
        "endpoint",
        "tool",
        "status",
        "outcome",
        "started_at",
    ] {
        assert!(first.get(key).is_some(), "{key} missing from {first:?}");
    }
    assert!(first.get("inputs").is_none() && first.get("children").is_none());

    // Pages of two: no overlap, no gap, the same total; none holds the foreign run.
    let mut paged = BTreeSet::new();
    for offset in (0..own.len()).step_by(2) {
        let (_, page) = list(&w, &mine, &format!("limit=2&offset={offset}")).await;
        assert_eq!(page["total"], json!(own.len()), "{page:?}");
        let got = ids(&page);
        assert!(got.len() <= 2 && got.is_disjoint(&paged), "{page:?}");
        paged.extend(got);
    }
    assert_eq!(paged, own);
    assert!(!paged.contains(&foreign) && paged.is_disjoint(&foreign_children));

    // A facet narrows within what is visible; `limit=0` is the total alone.
    let (_, children_only) = list(&w, &mine, "endpoint=b&order=asc").await;
    assert_eq!(children_only["total"], json!(3), "{children_only:?}");
    assert!(
        children_only["items"]
            .as_array()
            .is_some_and(|v| v.iter().all(|r| r["endpoint"] == json!("b")))
    );
    let (_, counted) = list(&w, &mine, "limit=0&status=succeeded").await;
    assert_eq!(counted["items"], json!([]));
    assert_eq!(counted["total"], json!(own.len()));
    let (_, capped) = list(&w, &mine, "limit=9999").await;
    assert_eq!(capped["limit"], json!(500));

    // An unrestricted admin token sees the foreign run too: the narrowing was visibility.
    let (_, admin) = w.user_token(&["member", "admin"]).await?;
    let (_, all) = list(&w, &admin, "limit=500").await;
    assert!(ids(&all).contains(&foreign), "{all:?}");
    assert_eq!(all["total"], json!(own.len() + 1 + foreign_children.len()));
    w.db.teardown().await
}

#[tokio::test]
async fn a_bad_query_is_a_400_and_no_bearer_a_401() -> Result<()> {
    let w = world(&[]).await?;
    let (_, token) = w.user_token(&["member", "endpoint.a.call"]).await?;
    for query in [
        "q=fetch",
        "tag=x",
        "tag_mode=all",
        "bogus=1",
        "status=nope",
        "outcome=fine",
        "scope=elsewhere",
        "sort=finished_at",
        "order=up",
        "limit=many",
        "offset=-1",
        "endpoint=Not%20A%20Slug",
    ] {
        let (status, body) = list(&w, &token, query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body:?}");
        assert!(body["error"].is_string(), "{query}: {body:?}");
    }
    let (status, headers, _) = w
        .request(Method::GET, "/api/v1/runs", None, None, None)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(headers.get(header::WWW_AUTHENTICATE).is_some());
    // The admin's session cookie is no bearer either.
    let (status, _, _) = w
        .request(
            Method::GET,
            "/api/v1/runs",
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    w.db.teardown().await
}

/// A token of `user`'s restricted to `endpoint`.
async fn mint(w: &World, user: uuid::Uuid, endpoint: &str) -> Result<String> {
    let minted = w
        .stores
        .service_token()
        .mint(
            user,
            endpoint.to_owned(),
            None,
            [slug(endpoint)].into(),
            false,
        )
        .await?;
    Ok(minted.plaintext)
}

#[tokio::test]
async fn a_restricted_token_lists_only_runs_through_its_endpoints_or_under_them() -> Result<()> {
    let w = world(&[]).await?;
    let (user, all) = w
        .user_token(&["member", "endpoint.a.call", "endpoint.b.call"])
        .await?;
    let (parent, children) = run(&w, &all, "/api/v1/a/fetch").await?;
    let (direct_b, _) = run(&w, &all, "/api/v1/b/fetch").await?;
    let only_a = mint(&w, user, "a").await?;
    let only_b = mint(&w, user, "b").await?;

    // Through `a`: the parent and the child under it, never the direct run of `b`.
    let (status, page) = list(&w, &only_a, "").await;
    assert_eq!(status, StatusCode::OK, "{page:?}");
    let through_a: BTreeSet<String> = children.iter().cloned().chain([parent]).collect();
    assert_eq!(ids(&page), through_a);
    assert_eq!(page["total"], json!(through_a.len()));

    // Through `b`: the direct run and the child (itself a run of `b`), never the parent on `a`.
    let (_, page) = list(&w, &only_b, "").await;
    let through_b: BTreeSet<String> = children.iter().cloned().chain([direct_b]).collect();
    assert_eq!(ids(&page), through_b);
    assert_eq!(page["total"], json!(through_b.len()));

    // An admin's token restricted to `a` lists the same: the grant binds `admin` too.
    let (_, admin_a) = w.restricted_token(&["member", "admin"], &["a"]).await?;
    let (_, page) = list(&w, &admin_a, "").await;
    assert_eq!(ids(&page), through_a);
    assert_eq!(page["total"], json!(through_a.len()));
    w.db.teardown().await
}

#[tokio::test]
async fn a_space_token_lists_only_the_runs_it_started() -> Result<()> {
    let w = world(&[]).await?;
    let (token_id, token) = w.space_token(&["a"]).await?;
    let (_, other) = w.space_token(&["a"]).await?;
    let (_, user) = w.user_token(&["member", "endpoint.a.call"]).await?;
    let (own, own_children) = run(&w, &token, "/api/v1/a/fetch").await?;
    let (theirs, _) = run(&w, &other, "/api/v1/a/fetch").await?;
    let (users, _) = run(&w, &user, "/api/v1/a/fetch").await?;

    let (status, page) = list(&w, &token, "limit=500").await;
    assert_eq!(status, StatusCode::OK, "{page:?}");
    let got = ids(&page);
    assert!(got.contains(&own), "{page:?}");
    assert!(got.is_subset(&own_children.iter().cloned().chain([own.clone()]).collect()));
    assert!(!got.contains(&theirs) && !got.contains(&users));
    assert_eq!(
        page["total"],
        json!(got.len()),
        "the total counts its own runs only"
    );
    for stored in w.runs_of("a").await? {
        if got.contains(&stored.id.to_string()) {
            assert_eq!(stored.initiator_token_id, Some(token_id));
        }
    }
    // A space token has no person, so no personal runs: `scope=personal` matches nothing.
    let (status, personal) = list(&w, &token, "scope=personal").await;
    assert_eq!(status, StatusCode::OK, "{personal:?}");
    assert_eq!(personal["total"], json!(0), "{personal:?}");
    assert_eq!(personal["items"], json!([]));
    let (_, space) = list(&w, &token, "scope=space&limit=500").await;
    assert_eq!(ids(&space), got, "its own runs are space runs");
    w.db.teardown().await
}
