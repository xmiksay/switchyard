//! Issue #52, repairing after the upgrade never deadlocks: a `read` endpoint listing two scripts
//! m0018 made `write` fails on the first; declaring that one `read` moves its plan error to the
//! second. That is progress, not a new problem — a draft saves, the combined set approves, and a
//! save-and-apply of one script goes through while the other still breaks the endpoint.

use crate::common::versions;
use crate::declared_access_upgrade::{plans, script, upgrade};
use crate::nested_support::{self, endpoint, slug};

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use switchyard::model::{Access, EndpointItem, Scope};
use switchyard::versioning::problems::space_problems;

/// `e1` (ceiling `read`) lists `s1` and `s2`, both upgraded to `write`: broken on `s1`.
async fn broken_world() -> Result<nested_support::World> {
    let w = nested_support::world(&[]).await?;
    let items = vec![
        EndpointItem::Script(slug("s1")),
        EndpointItem::Script(slug("s2")),
    ];
    versions::put(
        &w.stores,
        w.admin_id,
        vec![
            versions::script(&script(Scope::Space, "s1", Access::Read)),
            versions::script(&script(Scope::Space, "s2", Access::Read)),
            versions::endpoint(&endpoint(Scope::Space, "e1", items)),
        ],
    )
    .await?;
    upgrade(&w, &["s1", "s2"]).await?;
    assert!(!plans(&w, Scope::Space, "e1").await?);
    Ok(w)
}

/// Declares space script `name` `read` (`?apply=true` with `apply`) as `cookie`.
async fn declare_read(
    w: &nested_support::World,
    cookie: &str,
    name: &str,
    apply: bool,
) -> (StatusCode, Value) {
    let path = format!(
        "/api/scripts/{name}{}",
        if apply { "?apply=true" } else { "" }
    );
    let body = json!({"slug": name, "scope": "space", "access": "read", "source": "1",
                     "params": [], "instances": [], "budgets": {}, "tags": [],
                     "output_schema": {}});
    w.json(Method::PUT, &path, None, Some(cookie), Some(body))
        .await
}

#[tokio::test]
async fn drafts_repair_one_script_at_a_time_and_approve_together() -> Result<()> {
    let w = broken_world().await?;
    let (_, editor) = w.cookie(&["member", "editor"]).await?;
    for name in ["s1", "s2"] {
        let (status, body) = declare_read(&w, &editor, name, false).await;
        assert!(status.is_success(), "draft {name}: {status} {body:?}");
    }

    let (_, approver) = w.cookie(&["member", "approver"]).await?;
    let (status, sets) = w
        .json(Method::GET, "/api/changes", None, Some(&approver), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{sets:?}");
    let sets = sets["items"].as_array().cloned().unwrap_or_default();
    assert_eq!(sets.len(), 1, "one change set: {sets:?}");
    let slugs: Vec<&str> = sets[0]["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["slug"].as_str())
        .collect();
    for name in ["s1", "s2"] {
        assert!(slugs.contains(&name), "{name} not in {slugs:?}");
    }
    let version = sets[0]["entries"][0]["version_id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let (status, body) = w
        .json(
            Method::POST,
            &format!("/api/changes/{version}/approve"),
            None,
            Some(&approver),
            Some(json!({"set_hash": sets[0]["set_hash"]})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert!(plans(&w, Scope::Space, "e1").await?);
    let problems = space_problems(&w.stores).await.expect("readable");
    assert!(problems.is_empty(), "{problems:?}");
    w.db.teardown().await
}

#[tokio::test]
async fn save_and_apply_repairs_one_script_at_a_time() -> Result<()> {
    let w = broken_world().await?;
    let (_, approver) = w.cookie(&["member", "editor", "approver"]).await?;
    let (status, body) = declare_read(&w, &approver, "s1", true).await;
    assert!(status.is_success(), "apply s1: {status} {body:?}");
    // Still broken, now on `s2`.
    assert!(!plans(&w, Scope::Space, "e1").await?);
    let problems = space_problems(&w.stores).await.expect("readable");
    let listed = format!("{problems:?}");
    assert!(listed.contains(r#"script \"s2\""#), "{listed}");
    let (status, body) = declare_read(&w, &approver, "s2", true).await;
    assert!(status.is_success(), "apply s2: {status} {body:?}");
    assert!(plans(&w, Scope::Space, "e1").await?);
    w.db.teardown().await
}
