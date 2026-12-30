//! Issue #53, where an object's tags go when its draft does: a draft-only space object (and an
//! api_call of a pending service) forgets its tags when the draft is discarded, rejected or
//! withdrawn, while an approved object whose pending edit is dropped keeps them; a runner's and a
//! token's key is stored canonical; concurrent saves of one object's tags both succeed; an
//! object gone by the time its tags are written gets none; and a space runner a member sees is
//! refused (`403`), not hidden.

use crate::api_support;

use std::collections::BTreeSet;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use api_support::{Harness, admin, approve_all, as_cookie, setup};
use switchyard::model::TagKind;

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

async fn create(h: &Harness, cookie: &str, path: &str, body: Value) {
    let (status, resp) = as_cookie(h, cookie, Method::POST, path, Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{path}: {resp:?}");
}

fn space_service(slug: &str) -> Value {
    let base = format!("https://{slug}.example.com");
    json!({"slug": slug, "scope": "space", "base_url": base, "origin_allowlist": [base],
        "timeout_ms": 5000, "max_concurrency": 4, "max_response_bytes": 100000})
}

fn space_call(slug: &str, service: &str) -> Value {
    json!({"slug": slug, "scope": "space", "service": service, "method": "GET",
        "path_template": "/x", "access": "read"})
}

fn space_script(slug: &str, source: &str) -> Value {
    json!({"slug": slug, "scope": "space", "output_schema": {}, "source": source})
}

/// Decides every open change set (`approve`, `reject` or `discard`) as the admin.
async fn decide_all(h: &Harness, decision: &str) {
    let (status, sets) = admin(h, Method::GET, "/api/changes?limit=500", None).await;
    assert_eq!(status, StatusCode::OK, "{sets:?}");
    for set in sets["items"].as_array().cloned().unwrap_or_default() {
        let version = set["entries"][0]["version_id"].as_str().expect("a version");
        let (status, resp) = admin(
            h,
            Method::POST,
            &format!("/api/changes/{version}/{decision}"),
            Some(json!({"set_hash": set["set_hash"]})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{decision}: {resp:?}");
    }
}

async fn tags_of(h: &Harness, kind: TagKind, key: &str) -> Result<Vec<String>> {
    Ok(h.stores.tag().of_object(kind, key).await?)
}

#[tokio::test]
async fn a_discarded_draft_takes_its_tags_and_a_new_object_starts_untagged() -> Result<()> {
    let h = setup().await?;
    new_tag(&h, "t").await;
    let (_, editor) = h.cookie_for(&["member", "editor"]).await?;
    create(&h, &editor, "/api/scripts", space_script("draft-s", "1")).await;
    let (status, body) = tag(&h, &editor, "script", "draft-s", &["t"]).await;
    assert_eq!((status, &body["tags"]), (StatusCode::OK, &json!(["t"])));

    decide_all(&h, "discard").await;
    assert!(tags_of(&h, TagKind::Script, "draft-s").await?.is_empty());
    // Someone's personal script of the same slug inherits nothing.
    let (_, bob) = h.cookie_for(&["member"]).await?;
    let personal = json!({"slug": "draft-s", "output_schema": {}, "source": "1"});
    create(&h, &bob, "/api/scripts", personal).await;
    let (_, one) = as_cookie(&h, &bob, Method::GET, "/api/scripts/draft-s", None).await;
    assert_eq!(one["tags"], json!([]));
    h.db.teardown().await
}

#[tokio::test]
async fn a_rejected_service_draft_takes_its_api_calls_tags() -> Result<()> {
    let h = setup().await?;
    new_tag(&h, "t").await;
    let cookie = h.admin_cookie.clone();
    create(&h, &cookie, "/api/services", space_service("rej-svc")).await;
    create(
        &h,
        &cookie,
        "/api/api_calls",
        space_call("rej-call", "rej-svc"),
    )
    .await;
    for (kind, key) in [("service", "rej-svc"), ("api_call", "rej-call")] {
        let (status, body) = tag(&h, &cookie, kind, key, &["t"]).await;
        assert_eq!(status, StatusCode::OK, "{kind}: {body:?}");
    }
    decide_all(&h, "reject").await;
    assert!(tags_of(&h, TagKind::Service, "rej-svc").await?.is_empty());
    assert!(tags_of(&h, TagKind::ApiCall, "rej-call").await?.is_empty());
    h.db.teardown().await
}

#[tokio::test]
async fn an_approved_object_keeps_its_tags_when_its_edit_is_dropped() -> Result<()> {
    let h = setup().await?;
    new_tag(&h, "t").await;
    let cookie = h.admin_cookie.clone();
    create(&h, &cookie, "/api/services", space_service("kept-svc")).await;
    create(
        &h,
        &cookie,
        "/api/api_calls",
        space_call("kept-call", "kept-svc"),
    )
    .await;
    create(&h, &cookie, "/api/scripts", space_script("kept-s", "1")).await;
    approve_all(&h).await;
    for (kind, key) in [
        ("service", "kept-svc"),
        ("api_call", "kept-call"),
        ("script", "kept-s"),
    ] {
        let (status, body) = tag(&h, &cookie, kind, key, &["t"]).await;
        assert_eq!(status, StatusCode::OK, "{kind}: {body:?}");
    }

    // A pending edit of each, plus a draft-only api_call of the approved service, discarded.
    let edit = json!({"output_schema": {}, "source": "2"});
    let (status, resp) = admin(&h, Method::PUT, "/api/scripts/kept-s", Some(edit)).await;
    assert_eq!(status, StatusCode::OK, "{resp:?}");
    create(
        &h,
        &cookie,
        "/api/api_calls",
        space_call("new-call", "kept-svc"),
    )
    .await;
    let (status, _) = tag(&h, &cookie, "api_call", "new-call", &["t"]).await;
    assert_eq!(status, StatusCode::OK);
    decide_all(&h, "discard").await;

    assert_eq!(tags_of(&h, TagKind::Script, "kept-s").await?, ["t"]);
    assert_eq!(tags_of(&h, TagKind::Service, "kept-svc").await?, ["t"]);
    assert_eq!(tags_of(&h, TagKind::ApiCall, "kept-call").await?, ["t"]);
    assert!(tags_of(&h, TagKind::ApiCall, "new-call").await?.is_empty());
    h.db.teardown().await
}

#[tokio::test]
async fn a_withdrawn_draft_takes_its_tags() -> Result<()> {
    let h = setup().await?;
    new_tag(&h, "t").await;
    let cookie = h.admin_cookie.clone();
    create(&h, &cookie, "/api/scripts", space_script("gone-s", "1")).await;
    let (status, _) = tag(&h, &cookie, "script", "gone-s", &["t"]).await;
    assert_eq!(status, StatusCode::OK);
    let (status, resp) = admin(&h, Method::DELETE, "/api/scripts/gone-s", None).await;
    assert!(status.is_success(), "{status} {resp:?}");
    assert!(tags_of(&h, TagKind::Script, "gone-s").await?.is_empty());
    h.db.teardown().await
}

/// A runner's and a token's key is stored as the canonical uuid, however the path spells it.
#[tokio::test]
async fn an_id_key_is_stored_canonical() -> Result<()> {
    let h = setup().await?;
    new_tag(&h, "t").await;
    let token = h
        .stores
        .service_token()
        .mint(h.admin_id, "t".into(), None, BTreeSet::new(), false)
        .await?;
    let id = token.record.id.to_string();
    let shouted = id.to_uppercase();
    let (status, body) = tag(&h, &h.admin_cookie, "token", &shouted, &["t"]).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(tags_of(&h, TagKind::Token, &id).await?, ["t"]);
    assert!(tags_of(&h, TagKind::Token, &shouted).await?.is_empty());
    let (_, list) = admin(&h, Method::GET, "/api/tokens", None).await;
    let row = list["items"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["id"] == json!(id)))
        .context("the token's row")?;
    assert_eq!(row["tags"], json!(["t"]));
    h.db.teardown().await
}

/// Two saves of one object's tags at once both succeed (no primary-key race), and the object
/// ends with one of the two sets whole.
#[tokio::test]
async fn concurrent_assigns_of_one_object_both_succeed() -> Result<()> {
    let h = setup().await?;
    for t in ["a", "b", "c"] {
        new_tag(&h, t).await;
    }
    let racy = json!({"slug": "racy", "output_schema": {}, "source": "1"});
    create(&h, &h.admin_cookie.clone(), "/api/scripts", racy).await;
    let store = h.stores.tag();
    let one: BTreeSet<String> = ["a".to_owned(), "b".to_owned()].into();
    let two: BTreeSet<String> = ["b".to_owned(), "c".to_owned()].into();
    for _ in 0..10 {
        let (x, y) = tokio::join!(
            store.assign(TagKind::Script, "racy", &one),
            store.assign(TagKind::Script, "racy", &two),
        );
        x?;
        y?;
        let now: BTreeSet<String> = store
            .of_object(TagKind::Script, "racy")
            .await?
            .into_iter()
            .collect();
        assert!(now == one || now == two, "{now:?}");
    }
    h.db.teardown().await
}

/// The tag write checks (and share-locks) the object in its own transaction: one deleted after
/// the API's permission check — or never there — answers `NotFound` and keeps no orphan tag.
#[tokio::test]
async fn an_object_gone_before_the_write_gets_no_tags() -> Result<()> {
    let h = setup().await?;
    new_tag(&h, "t").await;
    let wanted: BTreeSet<String> = ["t".to_owned()].into();
    let store = h.stores.tag();
    for (kind, key) in [
        (TagKind::Script, "never-made"),
        (TagKind::Runner, "00000000-0000-0000-0000-000000000000"),
        (TagKind::Var, "space:NOPE"),
    ] {
        let err = store
            .assign(kind, key, &wanted)
            .await
            .expect_err("no object");
        assert!(
            matches!(err, switchyard::store::StoreError::NotFound),
            "{kind}: {err:?}"
        );
        assert!(tags_of(&h, kind, key).await?.is_empty(), "{kind}");
    }
    // A draft-only space object is backed by its pending version.
    let (_, editor) = h.cookie_for(&["member", "editor"]).await?;
    create(&h, &editor, "/api/scripts", space_script("only-draft", "1")).await;
    assert_eq!(
        store.assign(TagKind::Script, "only-draft", &wanted).await?,
        ["t"]
    );
    h.db.teardown().await
}

/// A space runner every member sees: tagging it without `admin` is `403`, not `404`; `/api/me`
/// says whether personal runners are on.
#[tokio::test]
async fn a_visible_space_runner_is_forbidden_not_missing() -> Result<()> {
    let h = setup().await?;
    new_tag(&h, "t").await;
    let body = json!({"name": "shared", "scope": "space", "labels": ["x"]});
    let (status, made) = admin(&h, Method::POST, "/api/runners", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{made:?}");
    let id = made["runner"]["id"]
        .as_str()
        .context("runner id")?
        .to_owned();
    let (_, member) = h.cookie_for(&["member", "editor"]).await?;
    let (status, body) = tag(&h, &member, "runner", &id, &["t"]).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body:?}");
    let (status, _) = tag(&h, &h.admin_cookie, "runner", &id, &["t"]).await;
    assert_eq!(status, StatusCode::OK);
    // The SPA's `canTag` needs to know whether personal runners are on (the harness: on).
    let (_, me) = as_cookie(&h, &member, Method::GET, "/api/me", None).await;
    assert_eq!(me["personal_runners"], json!(true), "{me:?}");
    h.db.teardown().await
}
