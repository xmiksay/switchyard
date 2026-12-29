//! Issue #52, the upgrade: m0018 makes every existing script `write`, so a `read` endpoint listing
//! one stops planning. Save and approval refuse only a problem the change **introduces**: an
//! unrelated change and a fix of one of two broken endpoints go through, a new break does not —
//! in the space (`versioning::check`) and in a personal scope (`validate_change`). A different
//! error on an endpoint that already fails is a new one.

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
pub(crate) fn script(scope: Scope, name: &str, access: Access) -> ScriptDef {
    let mut s = trigger_support::script(scope, name, "1", &[], &[]);
    s.access = access;
    s
}

/// What m0018 did to `scripts` (the live row `write`; the approved content with no `access`,
/// which reads as `write`), behind every check's back.
pub(crate) async fn upgrade(w: &nested_support::World, scripts: &[&str]) -> Result<()> {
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

pub(crate) async fn plans(
    w: &nested_support::World,
    scope: Scope,
    name: &str,
) -> Result<bool, ResolveError> {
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
    // What the startup warning logs: one plan failure per broken endpoint, naming it.
    let problems = space_problems(&w.stores).await.expect("readable");
    for key in [r#"endpoint "e1": "#, r#"endpoint "e2": "#] {
        assert!(
            problems.values().any(|m| m.starts_with(key)),
            "{key} not in {problems:?}"
        );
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

/// A different plan error on an endpoint that already fails to plan is a new problem: an `e1`
/// that lists a `write` script, changed to nest `e2` (broken the same way) first, now fails on
/// `e2` — refused with 422, not approved unseen. No pack rule changes, only the plan's error.
#[tokio::test]
async fn a_different_error_on_a_broken_endpoint_is_refused() -> Result<()> {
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
    let before = space_problems(&w.stores).await.expect("readable");

    let (_, cookie) = w.cookie(&["member", "admin"]).await?;
    let (status, body) = w
        .json(
            Method::PUT,
            "/api/endpoints/e1?apply=true",
            None,
            Some(&cookie),
            Some(
                json!({"slug": "e1", "scope": "space", "write_ceiling": "read",
                        "items": [{"endpoint": "e2"}, {"script": "s1"}]}),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body:?}");
    let text = body.to_string();
    assert!(
        text.contains(r#"endpoint \"e1\": endpoint \"e2\""#),
        "the plan error: {body:?}"
    );
    // No pack rule (`endpoints.e1: …`) is new: before, keyed by the object alone, this passed.
    assert!(!text.contains("endpoints.e1"), "{body:?}");
    // Nothing changed: the space has exactly the problems it had.
    assert_eq!(space_problems(&w.stores).await.expect("readable"), before);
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
