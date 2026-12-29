//! "Save and approve" (roadmap Fáze H): without four eyes, an approver's space write with
//! `?apply=true` is proposed and approved in one transaction — the live row exists at once and
//! the audit records `change_sets.applied_directly`. With four eyes on, or for an editor, it is
//! `403`; a set holding someone else's draft is `409`; an invalid one is `422` and fails whole.
//! Nothing is written by a refusal.

use crate::api_support;

use anyhow::{Context, Result};
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::{Value, json};
use tower::ServiceExt;

use api_support::{Harness, admin, as_cookie, setup};
use switchyard::model::Scope;

async fn count(h: &Harness, sql: &str) -> Result<i64> {
    h.db.conn
        .query_one(Statement::from_string(DatabaseBackend::Postgres, sql))
        .await?
        .context("a row")?
        .try_get::<i64>("", "n")
        .context("n")
}

async fn live_script(h: &Harness, slug: &str) -> Result<bool> {
    Ok(h.stores
        .script()
        .get(Scope::Space, &slug.parse()?)
        .await?
        .is_some())
}

fn script(slug: &str) -> Value {
    json!({"slug": slug, "scope": "space", "output_schema": {}, "source": "1", "access": "read"})
}

#[tokio::test]
async fn an_approver_saves_and_approves_at_once() -> Result<()> {
    let h = setup().await?;
    let (status, view) = admin(
        &h,
        Method::POST,
        "/api/scripts?apply=true",
        Some(script("now")),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{view:?}");
    assert!(live_script(&h, "now").await?, "no live row");
    assert_eq!(
        count(&h, "SELECT count(*) AS n FROM change_sets WHERE applied_directly AND decision = 'approved' AND NOT four_eyes").await?,
        1
    );
    assert_eq!(
        count(
            &h,
            "SELECT count(*) AS n FROM versions WHERE slug = 'now' AND status = 'approved'"
        )
        .await?,
        1
    );
    let (status, history) = admin(&h, Method::GET, "/api/versions/script/now", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(history[0]["applied_directly"], json!(true), "{history:?}");
    let (_, me) = admin(&h, Method::GET, "/api/me", None).await;
    assert_eq!(me["can_apply"], json!(true));

    // Deleting with apply removes the live row at once.
    let (status, _) = admin(&h, Method::DELETE, "/api/scripts/now?apply=true", None).await;
    assert!(status.is_success(), "{status}");
    assert!(!live_script(&h, "now").await?, "the live row stayed");
    h.db.teardown().await
}

#[tokio::test]
async fn an_editor_may_not_and_nothing_is_written() -> Result<()> {
    let h = setup().await?;
    let (_, editor) = h.cookie_for(&["member", "editor"]).await?;
    let (status, _) = as_cookie(
        &h,
        &editor,
        Method::POST,
        "/api/scripts?apply=true",
        Some(script("e")),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(count(&h, "SELECT count(*) AS n FROM versions").await?, 0);
    let (_, me) = as_cookie(&h, &editor, Method::GET, "/api/me", None).await;
    assert_eq!(me["can_apply"], json!(false));
    h.db.teardown().await
}

#[tokio::test]
async fn four_eyes_forbid_it() -> Result<()> {
    let h = setup().await?;
    let mut cfg = switchyard::config::Config::for_tests();
    cfg.approval_four_eyes = true;
    let router = switchyard::server::build_router(h.db.app_state(cfg));
    let req = Request::post("/api/scripts?apply=true")
        .header(header::COOKIE, &h.admin_cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(script("x").to_string()))?;
    let resp = router.oneshot(req).await?;
    let status = resp.status();
    let body = resp.into_body().collect().await?.to_bytes();
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "{}",
        String::from_utf8_lossy(&body)
    );
    assert_eq!(count(&h, "SELECT count(*) AS n FROM versions").await?, 0);
    h.db.teardown().await
}

#[tokio::test]
async fn a_set_with_someone_elses_draft_is_a_conflict() -> Result<()> {
    let h = setup().await?;
    let (_, editor) = h.cookie_for(&["member", "editor"]).await?;
    let (status, _) = as_cookie(
        &h,
        &editor,
        Method::POST,
        "/api/scripts",
        Some(script("theirs")),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = admin(
        &h,
        Method::POST,
        "/api/endpoints?apply=true",
        Some(json!({"slug": "ep", "scope": "space", "items": [{"script": "theirs"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body:?}");
    assert_eq!(
        count(&h, "SELECT count(*) AS n FROM versions WHERE slug = 'ep'").await?,
        0
    );
    assert!(!live_script(&h, "theirs").await?);
    h.db.teardown().await
}

#[tokio::test]
async fn an_invalid_change_fails_whole() -> Result<()> {
    let h = setup().await?;
    let (status, body) = admin(
        &h,
        Method::POST,
        "/api/endpoints?apply=true",
        Some(json!({"slug": "ep", "scope": "space", "items": [{"script": "missing"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body:?}");
    assert_eq!(count(&h, "SELECT count(*) AS n FROM versions").await?, 0);
    assert_eq!(count(&h, "SELECT count(*) AS n FROM change_sets").await?, 0);
    h.db.teardown().await
}

/// The approver's own earlier draft joins the set; the set fails, and the draft is left exactly
/// as it was — pending, not approved, no live row — with nothing new beside it.
#[tokio::test]
async fn an_invalid_set_leaves_an_earlier_draft_untouched() -> Result<()> {
    let h = setup().await?;
    let (status, mine) = admin(&h, Method::POST, "/api/scripts", Some(script("mine"))).await;
    assert_eq!(status, StatusCode::CREATED, "{mine:?}");
    let draft = mine["pending"]["version_id"].clone();
    let (status, body) = admin(
        &h,
        Method::POST,
        "/api/endpoints?apply=true",
        Some(json!({"slug": "ep", "scope": "space",
            "items": [{"script": "mine"}, {"script": "mine"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body:?}");
    assert_eq!(count(&h, "SELECT count(*) AS n FROM versions").await?, 1);
    assert_eq!(
        count(
            &h,
            "SELECT count(*) AS n FROM versions WHERE slug = 'mine' AND status = 'pending'"
        )
        .await?,
        1
    );
    assert_eq!(count(&h, "SELECT count(*) AS n FROM change_sets").await?, 0);
    assert!(!live_script(&h, "mine").await?, "the draft went live");
    let (_, again) = admin(&h, Method::GET, "/api/scripts/mine", None).await;
    assert_eq!(again["pending"]["version_id"], draft, "{again:?}");
    assert_eq!(again["pending"]["state"], json!("new"));
    h.db.teardown().await
}
