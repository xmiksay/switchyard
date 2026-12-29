//! Issue #52, the upgrade: m0018 makes every existing script `write`, so a `read` endpoint listing
//! one stops planning. Save and approval refuse only a problem the change **introduces**: an
//! unrelated change and a fix of one of two broken endpoints go through, a new break does not —
//! in the space (`versioning::check`) and in a personal scope (`validate_change`).

use crate::common::versions;
use crate::nested_support::{self, endpoint, slug};
use crate::trigger_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use sea_orm::ConnectionTrait;
use serde_json::json;

use switchyard::model::{Access, EndpointItem, Scope, ScriptDef};
use switchyard::resolve::{ResolveError, build_plan};
use switchyard::versioning::problems::space_problems;

/// A script returning `1`, declared `access`.
fn script(scope: Scope, name: &str, access: Access) -> ScriptDef {
    let mut s = trigger_support::script(scope, name, "1", &[], &[]);
    s.access = access;
    s
}

/// What m0018 did to `scripts` (the live row `write`; the approved content with no `access`,
/// which reads as `write`), behind every check's back.
async fn upgrade(w: &nested_support::World, scripts: &[&str]) -> Result<()> {
    let list = scripts
        .iter()
        .map(|s| format!("'{s}'"))
        .collect::<Vec<_>>()
        .join(", ");
    w.db.conn
        .execute_unprepared(&format!(
            "UPDATE scripts SET access = 'write' WHERE slug IN ({list}); \
             UPDATE versions SET content = content - 'access' \
              WHERE kind = 'script' AND status = 'approved' AND slug IN ({list});"
        ))
        .await?;
    Ok(())
}

async fn plans(w: &nested_support::World, scope: Scope, name: &str) -> Result<bool, ResolveError> {
    match build_plan(&w.stores, scope, &slug(name)).await {
        Ok(_) => Ok(true),
        Err(ResolveError::AboveCeiling { .. }) => Ok(false),
        Err(e) => Err(e),
    }
}

#[tokio::test]
async fn the_space_is_fixed_one_endpoint_at_a_time() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    let e = |name: &str, s: &str| endpoint(Scope::Space, name, vec![EndpointItem::Script(slug(s))]);
    versions::put(
        &w.stores,
        w.admin_id,
        vec![
            versions::script(&script(Scope::Space, "s1", Access::Read)),
            versions::script(&script(Scope::Space, "s2", Access::Read)),
            versions::endpoint(&e("e1", "s1")),
            versions::endpoint(&e("e2", "s2")),
        ],
    )
    .await?;
    upgrade(&w, &["s1", "s2"]).await?;
    assert!(!plans(&w, Scope::Space, "e1").await?);
    assert!(!plans(&w, Scope::Space, "e2").await?);
    // What the startup warning logs: one plan failure per broken endpoint, keyed by it.
    let problems = space_problems(&w.stores).await.expect("readable");
    for key in [r#"endpoint "e1""#, r#"endpoint "e2""#] {
        assert!(problems.contains_key(key), "{key} not in {problems:?}");
    }

    // An unrelated change goes through.
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::script(&script(
            Scope::Space,
            "other",
            Access::Write,
        ))],
    )
    .await?;

    // A new break is refused — also one through a script that is already broken elsewhere.
    for (name, s) in [("e3", "other"), ("e4", "s1")] {
        let err = versions::propose(&w.stores, w.admin_id, vec![versions::endpoint(&e(name, s))])
            .await
            .expect_err("a new break");
        assert!(
            err.to_string().contains(&format!(
                r#"endpoints.{name}: script "{s}" is declared "write""#
            )),
            "{err}"
        );
    }

    // Fixed one by one: each fix is approved while the other endpoint is still broken.
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::script(&script(Scope::Space, "s1", Access::Read))],
    )
    .await?;
    assert!(plans(&w, Scope::Space, "e1").await?);
    assert!(!plans(&w, Scope::Space, "e2").await?);
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::script(&script(Scope::Space, "s2", Access::Read))],
    )
    .await?;
    assert!(plans(&w, Scope::Space, "e2").await?);
    let problems = space_problems(&w.stores).await.expect("readable");
    assert!(problems.is_empty(), "{problems:?}");
    w.db.teardown().await
}

#[tokio::test]
async fn a_personal_scope_is_fixed_one_endpoint_at_a_time() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    let (user, cookie) = w.cookie(&["member"]).await?;
    let call = |method: Method, path: String, body: serde_json::Value| {
        let (w, cookie) = (&w, &cookie);
        async move { w.json(method, &path, None, Some(cookie), Some(body)).await }
    };
    let script_body = |name: &str, access: &str| {
        json!({"slug": name, "scope": "personal", "access": access, "source": "1", "params": [],
               "instances": [], "budgets": {}, "tags": [], "output_schema": {}})
    };
    let endpoint_body = |name: &str, s: &str| {
        json!({"slug": name, "scope": "personal", "write_ceiling": "read",
               "items": [{"script": s}], "budgets": {}, "enabled": true})
    };
    for name in ["p1", "p2"] {
        let (status, body) = call(
            Method::POST,
            "/api/scripts".into(),
            script_body(name, "read"),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body:?}");
    }
    for (name, s) in [("pe1", "p1"), ("pe2", "p2")] {
        let (status, body) = call(
            Method::POST,
            "/api/endpoints".into(),
            endpoint_body(name, s),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body:?}");
    }
    w.db.conn
        .execute_unprepared("UPDATE scripts SET access = 'write' WHERE slug IN ('p1', 'p2')")
        .await?;
    let me = Scope::User(user);
    assert!(!plans(&w, me, "pe1").await?);

    // An unrelated change goes through; a new break does not.
    let (status, body) = call(
        Method::POST,
        "/api/scripts".into(),
        script_body("p3", "write"),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
    let (status, body) = call(
        Method::POST,
        "/api/endpoints".into(),
        endpoint_body("pe3", "p3"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body:?}");
    assert!(body.to_string().contains("pe3"), "{body:?}");

    // Fixed one by one.
    let (status, body) = call(
        Method::PUT,
        "/api/scripts/p1".into(),
        script_body("p1", "read"),
    )
    .await;
    assert!(status.is_success(), "{body:?}");
    assert!(plans(&w, me, "pe1").await?);
    assert!(!plans(&w, me, "pe2").await?);
    let (status, body) = call(
        Method::PUT,
        "/api/scripts/p2".into(),
        script_body("p2", "read"),
    )
    .await;
    assert!(status.is_success(), "{body:?}");
    assert!(plans(&w, me, "pe2").await?);
    w.db.teardown().await
}
