//! Issue #64: every list filters, sorts and pages on the server and answers `{items, total,
//! offset, limit}`. Tags (`any`/`all`), text, `version`, `scope`, field facets, sort, the 500 cap
//! and the `400`s — and above all, neither a page nor its total ever holds an object the caller
//! cannot read, however well a tag or `q` matches it.

use crate::api_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use api_support::{Harness, admin, approve_all, as_cookie, setup};

fn service(slug: &str, host: &str, space: bool) -> Value {
    let base = format!("https://{host}.example.com");
    let mut body = json!({"slug": slug, "base_url": base, "origin_allowlist": [base],
        "timeout_ms": 5000, "max_concurrency": 2, "max_response_bytes": 10000});
    if space {
        body["scope"] = json!("space");
    }
    body
}

async fn create(h: &Harness, cookie: &str, body: Value) {
    let (status, out) = as_cookie(h, cookie, Method::POST, "/api/services", Some(body)).await;
    assert!(status.is_success(), "{status} {out:?}");
}

async fn tag(h: &Harness, cookie: &str, slug: &str, tags: &[&str]) {
    let path = format!("/api/object_tags/service/{slug}");
    let (status, out) = as_cookie(h, cookie, Method::PUT, &path, Some(json!({"tags": tags}))).await;
    assert_eq!(status, StatusCode::OK, "{out:?}");
}

/// The slugs of a page, and its total.
fn slugs(page: &Value) -> (Vec<String>, u64) {
    let items = page["items"]
        .as_array()
        .unwrap_or_else(|| panic!("no items in {page:?}"));
    let slugs = items
        .iter()
        .map(|r| r["slug"].as_str().unwrap_or_default().to_owned())
        .collect();
    (slugs, page["total"].as_u64().unwrap_or(u64::MAX))
}

struct World {
    h: Harness,
    alice: String,
    bob: String,
}

/// Space: `space-crm` (approved, tags crm), `space-new` (pending). Alice: `alice-crm` (crm),
/// `alice-both` (crm + mail). Bob: `bob-both` (crm + mail, its host says `alice`).
async fn world() -> Result<World> {
    let h = setup().await?;
    for t in ["crm", "mail"] {
        let (status, _) = admin(&h, Method::POST, "/api/tags", Some(json!({"slug": t}))).await;
        assert_eq!(status, StatusCode::CREATED);
    }
    let (_, alice) = h.cookie_for(&["member"]).await?;
    let (_, bob) = h.cookie_for(&["member"]).await?;
    create(&h, &h.admin_cookie, service("space-crm", "crm", true)).await;
    approve_all(&h).await;
    create(&h, &h.admin_cookie, service("space-new", "new", true)).await;
    tag(&h, &h.admin_cookie, "space-crm", &["crm"]).await;
    create(&h, &alice, service("alice-crm", "crm-a", false)).await;
    create(&h, &alice, service("alice-both", "both-a", false)).await;
    tag(&h, &alice, "alice-crm", &["crm"]).await;
    tag(&h, &alice, "alice-both", &["crm", "mail"]).await;
    create(&h, &bob, service("bob-both", "alice-lookalike", false)).await;
    tag(&h, &bob, "bob-both", &["crm", "mail"]).await;
    Ok(World { h, alice, bob })
}

async fn list(w: &World, cookie: &str, query: &str) -> (StatusCode, Value) {
    let path = format!("/api/services{query}");
    as_cookie(&w.h, cookie, Method::GET, &path, None).await
}

async fn ok(w: &World, cookie: &str, query: &str) -> (Vec<String>, u64) {
    let (status, page) = list(w, cookie, query).await;
    assert_eq!(status, StatusCode::OK, "{query}: {page:?}");
    slugs(&page)
}

#[tokio::test]
async fn the_envelope_pages_in_the_default_order() -> Result<()> {
    let w = world().await?;
    let (status, page) = list(&w, &w.alice, "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["offset"], json!(0));
    assert_eq!(page["limit"], json!(50));
    // The space first, then the caller's own; the slug breaks ties.
    let all = slugs(&page);
    assert_eq!(
        all,
        (
            vec![
                "space-crm".into(),
                "space-new".into(),
                "alice-both".into(),
                "alice-crm".into()
            ],
            4
        )
    );
    assert_eq!(page["items"][0]["tags"], json!(["crm"]));

    let (first, total) = ok(&w, &w.alice, "?sort=slug&limit=2").await;
    assert_eq!(
        (first, total),
        (vec!["alice-both".into(), "alice-crm".into()], 4)
    );
    let (second, total) = ok(&w, &w.alice, "?sort=slug&limit=2&offset=2").await;
    assert_eq!(
        (second, total),
        (vec!["space-crm".into(), "space-new".into()], 4)
    );
    let (desc, _) = ok(&w, &w.alice, "?sort=slug&order=desc&limit=1").await;
    assert_eq!(desc, vec!["space-new".to_owned()]);
    let (status, capped) = list(&w, &w.alice, "?limit=100000").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(capped["limit"], json!(500));
    let (none, total) = ok(&w, &w.alice, "?limit=0").await;
    assert_eq!((none.len(), total), (0, 4));
    w.h.db.teardown().await
}

#[tokio::test]
async fn tags_match_any_or_all() -> Result<()> {
    let w = world().await?;
    let (any, total) = ok(&w, &w.alice, "?tag=mail&tag=crm&sort=slug").await;
    assert_eq!(total, 3);
    assert_eq!(any, vec!["alice-both", "alice-crm", "space-crm"]);
    let explicit = ok(&w, &w.alice, "?tag=mail&tag=crm&tag_mode=any&sort=slug").await;
    assert_eq!(explicit.1, 3);
    let (all, total) = ok(&w, &w.alice, "?tag=mail&tag=crm&tag_mode=all").await;
    assert_eq!((all, total), (vec!["alice-both".into()], 1));
    // A tag the store does not hold matches nothing under `all`.
    assert_eq!(
        ok(&w, &w.alice, "?tag=crm&tag=gone&tag_mode=all").await.1,
        0
    );
    w.h.db.teardown().await
}

#[tokio::test]
async fn text_version_scope_and_facets_combine() -> Result<()> {
    let w = world().await?;
    // `q` over slug and base URL, case-insensitive, every term.
    assert_eq!(
        ok(&w, &w.alice, "?q=CRM&sort=slug").await.0,
        vec!["alice-crm", "space-crm"]
    );
    assert_eq!(
        ok(&w, &w.alice, "?q=crm+a.example").await.0,
        vec!["alice-crm"]
    );
    assert_eq!(
        ok(&w, &w.alice, "?version=pending").await.0,
        vec!["space-new"]
    );
    assert_eq!(
        ok(&w, &w.alice, "?version=approved").await.0,
        vec!["space-crm"]
    );
    assert_eq!(
        ok(&w, &w.alice, "?version=approved&version=pending")
            .await
            .1,
        2
    );
    assert_eq!(
        ok(&w, &w.alice, "?scope=personal&sort=slug").await.0,
        vec!["alice-both", "alice-crm"]
    );
    assert_eq!(
        ok(&w, &w.alice, "?scope=space&tag=crm").await.0,
        vec!["space-crm"]
    );
    assert_eq!(ok(&w, &w.alice, "?scope=space&scope=personal").await.1, 4);
    w.h.db.teardown().await
}

#[tokio::test]
async fn neither_a_page_nor_its_total_reveals_another_users_object() -> Result<()> {
    let w = world().await?;
    // Bob's `bob-both` carries both tags and its host says "alice": it matches every one of
    // these, and alice must not learn it exists.
    for query in [
        "?tag=crm&tag=mail&tag_mode=all",
        "?q=alice",
        "?q=bob",
        "?scope=personal&tag=mail",
    ] {
        let (status, page) = list(&w, &w.alice, query).await;
        assert_eq!(status, StatusCode::OK);
        let (rows, total) = slugs(&page);
        assert!(!rows.contains(&"bob-both".to_owned()), "{query}: {page:?}");
        assert_eq!(
            total as usize,
            rows.len(),
            "{query}: the total counts only her rows"
        );
    }
    assert_eq!(ok(&w, &w.alice, "?q=bob").await.1, 0);
    assert_eq!(ok(&w, &w.alice, "?q=lookalike").await.1, 0);
    // Bob sees his own; an admin's `scope=personal` keeps its meaning: every user's.
    assert_eq!(ok(&w, &w.bob, "?q=lookalike").await.0, vec!["bob-both"]);
    let (rows, _) = ok(&w, &w.h.admin_cookie, "?scope=personal&sort=slug").await;
    assert_eq!(rows, vec!["alice-both", "alice-crm", "bob-both"]);
    w.h.db.teardown().await
}

#[tokio::test]
async fn a_bad_parameter_is_a_400_that_says_why() -> Result<()> {
    let w = world().await?;
    for (query, says) in [
        ("?sort=base_url", "expected one of slug|scope"),
        ("?order=sideways", "asc|desc"),
        ("?scope=global", "space|personal"),
        ("?version=draft", "pending|approved"),
        ("?tag_mode=most", "any|all"),
        ("?offset=-3", "non-negative"),
        ("?colour=red", "unknown list parameter"),
    ] {
        let (status, body) = list(&w, &w.alice, query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body:?}");
        assert!(body.to_string().contains(says), "{query}: {body:?}");
    }
    // An enum field facet of another list, and the run log's facets.
    let (status, _) = as_cookie(
        &w.h,
        &w.alice,
        Method::GET,
        "/api/endpoints?ceiling=admin",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) =
        as_cookie(&w.h, &w.alice, Method::GET, "/api/runs?status=done", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body:?}");
    let (status, _) = as_cookie(&w.h, &w.alice, Method::GET, "/api/runs?q=x", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // An offset beyond a Postgres `bigint` is refused while parsing, not by the database.
    let (status, body) = as_cookie(
        &w.h,
        &w.alice,
        Method::GET,
        "/api/runs?offset=18446744073709551615",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body:?}");
    assert!(body.to_string().contains("at most"), "{body:?}");
    let (status, _) = as_cookie(&w.h, &w.alice, Method::GET, "/api/tags?tag=crm", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    w.h.db.teardown().await
}

#[tokio::test]
async fn every_list_answers_the_envelope() -> Result<()> {
    let w = world().await?;
    for path in [
        "/api/services",
        "/api/api_calls",
        "/api/instances",
        "/api/authorizations",
        "/api/external_apps",
        "/api/scripts",
        "/api/commands",
        "/api/endpoints",
        "/api/agents",
        "/api/skills",
        "/api/hooks",
        "/api/schedules",
        "/api/runners",
        "/api/tokens",
        "/api/tokens?scope=space",
        "/api/vars",
        "/api/plugins",
        "/api/tags",
        "/api/grants",
        "/api/changes",
        "/api/runs",
        "/api/errors/state",
        "/api/errors/events",
    ] {
        let (status, page) = admin(&w.h, Method::GET, path, None).await;
        assert_eq!(status, StatusCode::OK, "{path}: {page:?}");
        let n = page["items"].as_array().map(Vec::len);
        assert!(n.is_some(), "{path}: {page:?}");
        assert!(
            page["total"]
                .as_u64()
                .is_some_and(|t| t as usize >= n.unwrap_or(0)),
            "{path}"
        );
        assert_eq!(page["limit"], json!(50), "{path}");
    }
    // Field facets keep the SPA's #53 URL keys.
    let (_, tags) = admin(&w.h, Method::GET, "/api/tags?colour=default&q=CRM", None).await;
    assert_eq!(slugs(&tags), (vec!["crm".into()], 1));
    let (_, sets) = admin(
        &w.h,
        Method::GET,
        "/api/changes?kind=service&change=created",
        None,
    )
    .await;
    assert_eq!(sets["total"], json!(1), "{sets:?}");
    let (_, none) = admin(&w.h, Method::GET, "/api/changes?kind=endpoint", None).await;
    assert_eq!(none["total"], json!(0));
    w.h.db.teardown().await
}
