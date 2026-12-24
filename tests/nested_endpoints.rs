//! Roadmap 2d "Hotovo": `tools/list` (and OpenAPI) without unapproved and unpermitted tools, and
//! `review` only for the runs of its endpoint — over nested endpoints. Decisions O2 (nesting in
//! the approved space is definer rights; a personal endpoint reaching a space one is gated on its
//! owner's `call`) and O3 (parent run + child run; a child's log flows up). Skipped without
//! `TEST_DATABASE_URL`.

mod common;
mod fixture;
mod nested_support;

use std::collections::BTreeSet;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::json;

use switchyard::model::{EndpointItem, Scope};
use switchyard::store::{RunChannel, RunTargetKind};
use switchyard::versioning::{DraftChange, propose};

use nested_support::{call, endpoint, slug, tool_value, world};

fn names(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

#[tokio::test]
async fn a_caller_of_a_sees_and_calls_bs_tools_through_a() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    let (_, token) = w.user_token(&["member", "endpoint.a.call"]).await?;

    // O2: B's tools (its alias applied, its write method above its ceiling absent) through A.
    assert_eq!(
        w.tools(&token, "a").await,
        Some(names(&["fetch", "slow-item", "via-b"]))
    );
    // B itself stays out of reach.
    let direct = w.rpc(&token, "b", "tools/list", json!({})).await;
    assert_eq!(direct["error"]["code"], json!(-32001), "{direct:?}");

    let response = w.call_tool(&token, "a", "fetch", json!({"id": "1"})).await;
    assert!(response["result"]["isError"].is_null(), "{response:?}");
    assert_eq!(tool_value(&response), json!({"id": "1", "title": "One"}));

    // O3: one run of A handing over to B, one child run of B doing the call.
    let parents = w.runs_of("a").await?;
    assert_eq!(parents.len(), 1);
    let parent = &parents[0];
    assert_eq!(parent.target_kind, RunTargetKind::Endpoint);
    assert_eq!(parent.target_slug, slug("b"));
    let children = w.runs_of("b").await?;
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].parent_run_id, Some(parent.id));
    assert_eq!(children[0].channel, RunChannel::Nested);
    assert_eq!(children[0].calls_made, 1);
    w.db.teardown().await
}

#[tokio::test]
async fn a_personal_endpoint_reaches_a_space_one_only_while_its_owner_may_call_it() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    for (perms, name, sees) in [
        (vec!["member"], "mine-without", false),
        (vec!["member", "endpoint.b.call"], "mine-with", true),
    ] {
        let (user, token) = w.user_token(&perms).await?;
        w.stores
            .endpoint()
            .create(&endpoint(
                Scope::User(user),
                name,
                vec![EndpointItem::Endpoint(slug("b"))],
            ))
            .await?;
        let tools = w.tools(&token, name).await.unwrap_or_default();
        assert_eq!(tools.contains("fetch"), sees, "{name}: {tools:?}");
        let response = w.call_tool(&token, name, "fetch", json!({"id": "1"})).await;
        if sees {
            assert_eq!(tool_value(&response), json!({"id": "1", "title": "One"}));
        } else {
            assert_eq!(response["error"]["code"], json!(-32602), "{response:?}");
        }
        // OpenAPI says exactly the same.
        let (status, doc) = w
            .json(
                Method::GET,
                &format!("/api/v1/{name}/openapi.json"),
                Some(&token),
                None,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{doc:?}");
        assert_eq!(
            doc["paths"].get(format!("/{name}/fetch")).is_some(),
            sees,
            "{doc:?}"
        );
    }
    w.db.teardown().await
}

#[tokio::test]
async fn a_pending_tool_of_b_is_absent_from_a_until_approved() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    let (_, token) = w.user_token(&["member", "endpoint.a.call"]).await?;
    let svc = nested_support::service(&w.fixture)?;
    let mut calls = nested_support::calls();
    calls.push((
        call(
            "list-items",
            http::Method::GET,
            "/items",
            switchyard::model::Access::Read,
        ),
        BTreeSet::new(),
    ));
    common::versions::propose(
        &w.stores,
        w.admin_id,
        vec![common::versions::service(&svc, &calls)],
    )
    .await?;
    assert!(
        !w.tools(&token, "a")
            .await
            .unwrap_or_default()
            .contains("list-items")
    );
    assert!(!openapi_lists(&w, &token, "/a/list-items").await);

    common::versions::approve_all(&w.stores, w.admin_id).await?;
    assert!(
        w.tools(&token, "a")
            .await
            .unwrap_or_default()
            .contains("list-items")
    );
    assert!(openapi_lists(&w, &token, "/a/list-items").await);
    w.db.teardown().await
}

async fn openapi_lists(w: &nested_support::World, token: &str, path: &str) -> bool {
    let (_, doc) = w
        .json(
            Method::GET,
            "/api/v1/a/openapi.json",
            Some(token),
            None,
            None,
        )
        .await;
    doc["paths"].get(path).is_some()
}

#[tokio::test]
async fn reviewers_read_their_endpoints_runs_and_the_children_under_them() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    let (_, token) = w.user_token(&["member", "endpoint.a.call"]).await?;
    w.call_tool(&token, "a", "fetch", json!({"id": "1"})).await;
    let parent = w.runs_of("a").await?[0].id;
    let child = w.runs_of("b").await?[0].id;

    let (_, review_a) = w.cookie(&["member", "endpoint.a.review"]).await?;
    let (_, review_b) = w.cookie(&["member", "endpoint.b.review"]).await?;
    let (_, approver) = w.cookie(&["member", "approver"]).await?;
    let read = |cookie: String, id: uuid::Uuid| {
        let w = &w;
        async move {
            w.json(
                Method::GET,
                &format!("/api/runs/{id}"),
                None,
                Some(&cookie),
                None,
            )
            .await
            .0
        }
    };
    // O3: A's log includes what happened under it; B's reviewer never sees A's run.
    assert_eq!(read(review_a.clone(), parent).await, StatusCode::OK);
    assert_eq!(read(review_a.clone(), child).await, StatusCode::OK);
    assert_eq!(read(review_b.clone(), child).await, StatusCode::OK);
    assert_eq!(read(review_b.clone(), parent).await, StatusCode::NOT_FOUND);
    assert_eq!(read(approver.clone(), parent).await, StatusCode::NOT_FOUND);
    assert_eq!(read(approver.clone(), child).await, StatusCode::NOT_FOUND);

    // The list filters the same way, and the parent's detail names its child.
    let (_, list) = w
        .json(Method::GET, "/api/runs", None, Some(&review_b), None)
        .await;
    let ids: Vec<&str> = list
        .as_array()
        .map(|l| l.iter().filter_map(|r| r["id"].as_str()).collect())
        .unwrap_or_default();
    assert_eq!(ids, vec![child.to_string().as_str()]);
    let (_, detail) = w
        .json(
            Method::GET,
            &format!("/api/runs/{parent}"),
            None,
            Some(&review_a),
            None,
        )
        .await;
    assert_eq!(detail["children"][0]["id"], json!(child.to_string()));
    w.db.teardown().await
}

#[tokio::test]
async fn a_cycle_and_a_tombstone_under_a_live_nesting_are_refused() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    let pending_before = switchyard::versioning::change_sets(&w.stores).await?.len();
    let mut b = endpoint(Scope::Space, "b", vec![EndpointItem::Endpoint(slug("a"))]);
    b.items.insert(0, EndpointItem::Instance(slug("svc-inst")));
    let cycle = propose(
        &w.stores,
        Some(w.admin_id),
        vec![common::versions::endpoint(&b)],
    )
    .await;
    assert!(cycle.is_err(), "a → b → a is refused");
    assert!(format!("{:?}", cycle.err()).contains("cycle"));

    // a → via-b → b is fine, but b → a would close it through the script.
    let tombstone = propose(
        &w.stores,
        Some(w.admin_id),
        vec![DraftChange::Delete {
            kind: switchyard::model::ObjectKind::Endpoint,
            slug: slug("b"),
        }],
    )
    .await;
    assert!(tombstone.is_err(), "b is nested by the approved a");
    assert_eq!(
        switchyard::versioning::change_sets(&w.stores).await?.len(),
        pending_before,
        "no version was left behind"
    );
    w.db.teardown().await
}

#[tokio::test]
async fn a_space_token_reaches_exactly_its_endpoints_and_its_own_runs() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    let (token_id, token) = w.space_token(&["a"]).await?;
    // O2: through A it sees B's tools; B itself is not in its list.
    assert_eq!(
        w.tools(&token, "a").await,
        Some(names(&["fetch", "slow-item", "via-b"]))
    );
    let direct = w.rpc(&token, "b", "tools/list", json!({})).await;
    assert_eq!(direct["error"]["code"], json!(-32001));
    // Never the control plane.
    let control = w
        .json(
            Method::POST,
            "/mcp",
            Some(&token),
            None,
            Some(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})),
        )
        .await
        .1;
    assert_eq!(control["error"]["code"], json!(-32001), "{control:?}");

    let (status, run) = w
        .json(
            Method::POST,
            "/api/v1/a/fetch",
            Some(&token),
            None,
            Some(json!({"id": "1"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{run:?}");
    let id = run["run_id"].as_str().unwrap_or_default().to_owned();
    let stored = w.runs_of("a").await?;
    assert_eq!(stored[0].initiator_token_id, Some(token_id));
    assert_eq!(stored[0].initiator_user_id, None);

    let (status, _) = w
        .json(
            Method::GET,
            &format!("/api/v1/runs/{id}"),
            Some(&token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "a space token reads its own run");
    let (_, other) = w.space_token(&["a"]).await?;
    let (status, _) = w
        .json(
            Method::GET,
            &format!("/api/v1/runs/{id}"),
            Some(&other),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not another token's");

    // Revoked: at once.
    w.stores.service_token().revoke(token_id).await?;
    let (status, _) = w
        .json(
            Method::POST,
            "/api/v1/a/fetch",
            Some(&token),
            None,
            Some(json!({"id": "1"})),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    w.db.teardown().await
}

#[tokio::test]
async fn a_change_of_b_cascades_to_what_nests_or_calls_it() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    // The world itself is the topological case: b, via-b (calling b) and a (nesting both)
    // were proposed and approved as one set. Now only b changes.
    let mut b = endpoint(
        Scope::Space,
        "b",
        vec![EndpointItem::Instance(slug("svc-inst"))],
    );
    b.instructions = Some("changed".to_owned());
    common::versions::propose(&w.stores, w.admin_id, vec![common::versions::endpoint(&b)]).await?;
    let sets = switchyard::versioning::change_sets(&w.stores).await?;
    assert_eq!(sets.len(), 1, "one connected set");
    let mut touched: Vec<String> = sets[0]
        .entries
        .iter()
        .map(|e| format!("{}:{}", e.pending.kind, e.pending.slug.as_str()))
        .collect();
    touched.sort();
    assert_eq!(touched, vec!["endpoint:a", "endpoint:b", "script:via-b"]);
    common::versions::approve_all(&w.stores, w.admin_id).await?;
    w.db.teardown().await
}
