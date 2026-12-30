//! Issue #53: the tag store (`/api/tags`, `admin`'s, every member reads it) and tagging
//! (`PUT /api/object_tags/{kind}/{key}`): whoever may change the object, at once and never as a
//! draft, unknown slugs dropped; list and get rows carry `tags`; another user's personal object
//! answers exactly like a missing one; a deleted tag or object forgets its assignments.

use crate::api_support;
use crate::route_authz::alices;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use api_support::{Harness, admin, approve_all, as_cookie, setup};

async fn new_tag(h: &Harness, slug: &str) {
    let (status, body) = admin(h, Method::POST, "/api/tags", Some(json!({"slug": slug}))).await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
}

async fn tag(
    h: &Harness,
    cookie: &str,
    kind: &str,
    key: &str,
    tags: &[&str],
) -> (StatusCode, Value) {
    as_cookie(
        h,
        cookie,
        Method::PUT,
        &format!("/api/object_tags/{kind}/{key}"),
        Some(json!({ "tags": tags })),
    )
    .await
}

/// The `tags` of the row keyed `key` (by `slug`, else `id`) in a list response.
fn row_tags(list: &Value, key: &str) -> Value {
    list["items"]
        .as_array()
        .and_then(|rows| {
            rows.iter()
                .find(|r| r["slug"] == json!(key) || r["id"] == json!(key))
        })
        .map(|r| r["tags"].clone())
        .unwrap_or_else(|| panic!("no row {key} in {list:?}"))
}

#[tokio::test]
async fn the_store_is_admins_and_every_member_reads_it() -> Result<()> {
    let h = setup().await?;
    let (status, body) = admin(
        &h,
        Method::POST,
        "/api/tags",
        Some(json!({"slug": "prod", "color": "#FF0000", "description": "live"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
    assert_eq!(
        body,
        json!({"slug": "prod", "name": "prod", "description": "live", "color": "#ff0000"})
    );
    let dup = admin(&h, Method::POST, "/api/tags", Some(json!({"slug": "prod"}))).await;
    assert_eq!(dup.0, StatusCode::CONFLICT);
    let bad = admin(
        &h,
        Method::POST,
        "/api/tags",
        Some(json!({"slug": "x", "color": "red"})),
    )
    .await;
    assert_eq!(bad.0, StatusCode::BAD_REQUEST);

    for perms in [&["member"][..], &["member", "editor", "approver"]] {
        let (_, cookie) = h.cookie_for(perms).await?;
        let (status, list) = as_cookie(&h, &cookie, Method::GET, "/api/tags", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(list["items"][0]["slug"], json!("prod"));
        let body = Some(json!({"slug": "mine"}));
        let made = as_cookie(&h, &cookie, Method::POST, "/api/tags", body).await;
        assert_eq!(made.0, StatusCode::FORBIDDEN, "{perms:?}");
        let put = Some(json!({"name": "x"}));
        let changed = as_cookie(&h, &cookie, Method::PUT, "/api/tags/prod", put).await;
        assert_eq!(changed.0, StatusCode::FORBIDDEN);
        let gone = as_cookie(&h, &cookie, Method::DELETE, "/api/tags/prod", None).await;
        assert_eq!(gone.0, StatusCode::FORBIDDEN);
    }

    // A PUT merges: an omitted field stays, `null` clears it; the slug stays.
    let (status, body) = admin(
        &h,
        Method::PUT,
        "/api/tags/prod",
        Some(json!({"name": "Production"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({"slug": "prod", "name": "Production", "description": "live", "color": "#ff0000"})
    );
    let (status, body) = admin(
        &h,
        Method::PUT,
        "/api/tags/prod",
        Some(json!({"description": null, "color": null})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({"slug": "prod", "name": "Production", "description": "", "color": null})
    );
    let missing = admin(&h, Method::PUT, "/api/tags/ghost", Some(json!({}))).await;
    assert_eq!(missing.0, StatusCode::NOT_FOUND);
    let (status, one) = admin(&h, Method::GET, "/api/tags/prod", None).await;
    assert_eq!(
        (status, &one["name"]),
        (StatusCode::OK, &json!("Production"))
    );
    assert_eq!(
        admin(&h, Method::DELETE, "/api/tags/prod", None).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        admin(&h, Method::GET, "/api/tags/prod", None).await.0,
        StatusCode::NOT_FOUND
    );
    h.db.teardown().await
}

#[tokio::test]
async fn an_editor_tags_a_space_object_at_once_and_unknown_slugs_drop() -> Result<()> {
    let h = setup().await?;
    new_tag(&h, "crm").await;
    let (_, editor) = h.cookie_for(&["member", "editor"]).await?;
    let base = "https://svc-tagged.example.com";
    let body = json!({"slug": "svc-tagged", "scope": "space", "base_url": base,
        "origin_allowlist": [base], "timeout_ms": 5000, "max_concurrency": 4,
        "max_response_bytes": 100000});
    let (status, resp) = as_cookie(&h, &editor, Method::POST, "/api/services", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{resp:?}");
    approve_all(&h).await;

    let (status, body) = tag(&h, &editor, "service", "svc-tagged", &["crm", "ghost"]).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body, json!({"tags": ["crm"]}));
    // No draft: the retag is no change of the definition.
    let (_, changes) = admin(&h, Method::GET, "/api/changes", None).await;
    assert_eq!(changes["items"], json!([]));
    let (_, one) = admin(&h, Method::GET, "/api/services/svc-tagged", None).await;
    assert_eq!(one["tags"], json!(["crm"]));
    let (_, list) = admin(&h, Method::GET, "/api/services", None).await;
    assert_eq!(row_tags(&list, "svc-tagged"), json!(["crm"]));

    let (_, member) = h.cookie_for(&["member"]).await?;
    assert_eq!(
        tag(&h, &member, "service", "svc-tagged", &[]).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        tag(&h, &editor, "service", "no-such", &["crm"]).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        tag(&h, &editor, "bogus", "svc-tagged", &[]).await.0,
        StatusCode::BAD_REQUEST
    );

    // Deleting the tag blocks nothing and forgets the assignment.
    admin(&h, Method::DELETE, "/api/tags/crm", None).await;
    let (_, one) = admin(&h, Method::GET, "/api/services/svc-tagged", None).await;
    assert_eq!(one["tags"], json!([]));
    h.db.teardown().await
}

/// Every taggable kind of Alice's personal space: she tags it, Bob and even an admin are told it
/// does not exist, and her lists show the tags.
#[tokio::test]
async fn a_personal_object_is_tagged_by_its_owner_alone() -> Result<()> {
    let h = setup().await?;
    new_tag(&h, "mine").await;
    let a = alices(&h).await?;
    let (_, bob) = h.cookie_for(&["member", "editor", "approver"]).await?;
    let kinds = [
        ("/api/services/", "service"),
        ("/api/api_calls/", "api_call"),
        ("/api/scripts/", "script"),
        ("/api/endpoints/", "endpoint"),
        ("/api/instances/", "instance"),
        ("/api/authorizations/", "authorization"),
        ("/api/commands/", "command"),
        ("/api/skills/", "skill"),
        ("/api/agents/", "agent"),
        ("/api/runners/", "runner"),
        ("/api/tokens/", "token"),
    ];
    for (prefix, kind) in kinds {
        let (_, key) = a
            .ids
            .iter()
            .find(|(p, _)| *p == prefix)
            .expect("alice has one");
        for stranger in [&bob, &h.admin_cookie] {
            let (status, _) = tag(&h, stranger, kind, key, &["mine"]).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{kind} {key}");
        }
        let (status, body) = tag(&h, &a.cookie, kind, key, &["mine"]).await;
        assert_eq!(status, StatusCode::OK, "{kind}: {body:?}");
        assert_eq!(body["tags"], json!(["mine"]));
        let list = prefix.trim_end_matches('/');
        let (status, rows) = as_cookie(&h, &a.cookie, Method::GET, list, None).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(row_tags(&rows, key), json!(["mine"]), "{list}");
    }
    let (_, one) = as_cookie(&h, &a.cookie, Method::GET, "/api/agents/a-agent", None).await;
    assert_eq!(one["tags"], json!(["mine"]));
    h.db.teardown().await
}

/// A slug used again starts untagged: the delete trigger forgets the old object's tags.
#[tokio::test]
async fn a_deleted_object_forgets_its_tags() -> Result<()> {
    let h = setup().await?;
    new_tag(&h, "t").await;
    let script = json!({"slug": "s-again", "output_schema": {}, "source": "1"});
    let make = || admin(&h, Method::POST, "/api/scripts", Some(script.clone()));
    assert_eq!(make().await.0, StatusCode::CREATED);
    let (status, _) = tag(&h, &h.admin_cookie, "script", "s-again", &["t"]).await;
    assert_eq!(status, StatusCode::OK);
    let gone = admin(&h, Method::DELETE, "/api/scripts/s-again", None).await;
    assert_eq!(gone.0, StatusCode::NO_CONTENT);
    assert_eq!(make().await.0, StatusCode::CREATED);
    let (_, one) = admin(&h, Method::GET, "/api/scripts/s-again", None).await;
    assert_eq!(one["tags"], json!([]));
    h.db.teardown().await
}

/// Partial updates of one tag at once never lose each other's field: each merges into the row
/// it locked (`TagStore::update_with`).
#[tokio::test]
async fn concurrent_partial_updates_keep_every_field() -> Result<()> {
    let h = setup().await?;
    new_tag(&h, "race").await;
    for round in 0..5 {
        let name = format!("n{round}");
        let color = format!("#00000{round}");
        let (a, b) = tokio::join!(
            admin(
                &h,
                Method::PUT,
                "/api/tags/race",
                Some(json!({"name": name}))
            ),
            admin(
                &h,
                Method::PUT,
                "/api/tags/race",
                Some(json!({"color": color}))
            ),
        );
        assert_eq!((a.0, b.0), (StatusCode::OK, StatusCode::OK), "{a:?} {b:?}");
        let (_, got) = admin(&h, Method::GET, "/api/tags/race", None).await;
        assert_eq!((&got["name"], &got["color"]), (&json!(name), &json!(color)));
    }
    h.db.teardown().await
}
