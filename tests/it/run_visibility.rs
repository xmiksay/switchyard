//! Run visibility for non-admins (`access::run_visibility` → `store::run`'s SQL twin of
//! `authz::can_read_run`) on both `/api/runs` and the MCP control plane's `run.list`/`run.get`:
//! the initiator, the owner of a personal run, and `endpoint.<slug>.review` for space runs of
//! that endpoint — nothing else, `admin` excepted. Run rows hold raw upstream bodies, so this is
//! an authorization boundary.

use crate::api_support;

use std::collections::BTreeSet;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

use switchyard::model::Scope;
use switchyard::store::{NewRun, RunFinish, RunOutcome};

use api_support::{Harness, admin, as_cookie, bearer, setup};

async fn run(h: &Harness, scope: Scope, initiator: Uuid, endpoint: &str) -> Result<Uuid> {
    let new = NewRun::for_tests(scope, Some(initiator), endpoint);
    Ok(h.stores
        .run()
        .create(&new, &RunFinish::for_tests(RunOutcome::Ok), &[])
        .await?)
}

/// The ids of a run page — whose total (issue #64) counts exactly the runs the caller may read.
fn ids(body: &Value) -> BTreeSet<String> {
    let rows = body["items"]
        .as_array()
        .unwrap_or_else(|| panic!("expected a page, got {body:?}"));
    assert_eq!(body["total"].as_u64(), Some(rows.len() as u64), "{body:?}");
    rows.iter()
        .map(|r| r["id"].as_str().expect("run id").to_owned())
        .collect()
}

fn set(runs: &[Uuid]) -> BTreeSet<String> {
    runs.iter().map(Uuid::to_string).collect()
}

async fn api_list(h: &Harness, cookie: &str) -> BTreeSet<String> {
    let (status, body) = as_cookie(h, cookie, Method::GET, "/api/runs", None).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    ids(&body)
}

async fn control_token(h: &Harness, user: Uuid) -> Result<String> {
    let minted = h
        .stores
        .service_token()
        .mint(user, "cp".to_owned(), None, BTreeSet::new(), true)
        .await?;
    Ok(minted.plaintext)
}

async fn tool(h: &Harness, token: &str, name: &str, arguments: Value) -> Value {
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments }
    });
    let (status, resp) = bearer(h, Method::POST, "/mcp", token, Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{resp:?}");
    resp
}

fn tool_text(resp: &Value) -> Value {
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("expected text content in {resp:?}"));
    serde_json::from_str(text).unwrap_or_else(|_| json!(text))
}

fn is_error(resp: &Value) -> bool {
    resp["result"]["isError"] == json!(true) || resp.get("error").is_some()
}

struct World {
    reviewer: (Uuid, String),
    plain: (Uuid, String),
    space_x: Uuid,
    space_y_by_plain: Uuid,
    carol_personal: Uuid,
}

/// carol makes a space run through `x`, one through `y`, and a personal run; `plain` makes one
/// space run through `y`; `reviewer` holds `endpoint.x.review` and made nothing.
async fn world(h: &Harness) -> Result<World> {
    let reviewer = h.cookie_for(&["member", "endpoint.x.review"]).await?;
    let plain = h.cookie_for(&["member"]).await?;
    let carol = h.db.create_user_with(&["member"]).await?;
    let space_x = run(h, Scope::Space, carol, "x").await?;
    run(h, Scope::Space, carol, "y").await?;
    let space_y_by_plain = run(h, Scope::Space, plain.0, "y").await?;
    let carol_personal = run(h, Scope::User(carol), carol, "z").await?;
    Ok(World {
        reviewer,
        plain,
        space_x,
        space_y_by_plain,
        carol_personal,
    })
}

#[tokio::test]
async fn api_runs_are_filtered_by_initiator_owner_and_review_claim() -> Result<()> {
    let h = setup().await?;
    let w = world(&h).await?;

    assert_eq!(
        api_list(&h, &w.reviewer.1).await,
        set(&[w.space_x]),
        "review on x shows x's space runs, never y's"
    );
    assert_eq!(
        api_list(&h, &w.plain.1).await,
        set(&[w.space_y_by_plain]),
        "a plain member sees only what they initiated"
    );
    let (_, everything) = admin(&h, Method::GET, "/api/runs", None).await;
    assert_eq!(ids(&everything).len(), 4, "admin sees every run");

    let path = format!("/api/runs/{}", w.carol_personal);
    for cookie in [&w.reviewer.1, &w.plain.1] {
        let (status, _) = as_cookie(&h, cookie, Method::GET, &path, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    let (status, body) = admin(&h, Method::GET, &path, None).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let path = format!("/api/runs/{}", w.space_x);
    let (status, _) = as_cookie(&h, &w.reviewer.1, Method::GET, &path, None).await;
    assert_eq!(status, StatusCode::OK, "the reviewer reads x's space run");
    let (status, _) = as_cookie(&h, &w.plain.1, Method::GET, &path, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    h.db.teardown().await
}

#[tokio::test]
async fn mcp_run_tools_apply_the_same_visibility() -> Result<()> {
    let h = setup().await?;
    let w = world(&h).await?;
    let reviewer = control_token(&h, w.reviewer.0).await?;
    let plain = control_token(&h, w.plain.0).await?;
    let admin_token = control_token(&h, h.admin_id).await?;

    let list = |token: String| {
        let h = &h;
        async move { ids(&tool_text(&tool(h, &token, "run.list", json!({})).await)) }
    };
    assert_eq!(list(reviewer.clone()).await, set(&[w.space_x]));
    assert_eq!(list(plain.clone()).await, set(&[w.space_y_by_plain]));
    assert_eq!(list(admin_token.clone()).await.len(), 4);

    let get = json!({ "id": w.carol_personal });
    for token in [&reviewer, &plain] {
        let resp = tool(&h, token, "run.get", get.clone()).await;
        assert!(is_error(&resp), "another user's personal run: {resp:?}");
    }
    let resp = tool(&h, &admin_token, "run.get", get).await;
    assert!(!is_error(&resp), "{resp:?}");
    assert_eq!(tool_text(&resp)["id"], json!(w.carol_personal));
    h.db.teardown().await
}

/// `scope=personal` is a person's own personal runs on `/api/runs` and `run.list` alike, and
/// `scope=space` their space runs (issue #79 left both as they were).
#[tokio::test]
async fn the_scope_facet_splits_a_users_runs_into_personal_and_space() -> Result<()> {
    let h = setup().await?;
    let (dave, cookie) = h.cookie_for(&["member"]).await?;
    let space = run(&h, Scope::Space, dave, "x").await?;
    let personal = run(&h, Scope::User(dave), dave, "z").await?;
    let token = control_token(&h, dave).await?;
    for (scope, expected) in [("personal", personal), ("space", space)] {
        let path = format!("/api/runs?scope={scope}");
        let (status, body) = as_cookie(&h, &cookie, Method::GET, &path, None).await;
        assert_eq!(status, StatusCode::OK, "{body:?}");
        assert_eq!(ids(&body), set(&[expected]), "{path}");
        let resp = tool(&h, &token, "run.list", json!({ "scope": scope })).await;
        assert_eq!(ids(&tool_text(&resp)), set(&[expected]), "run.list {scope}");
    }
    h.db.teardown().await
}
