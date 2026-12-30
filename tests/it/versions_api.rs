//! Roadmap 2c through the HTTP surfaces: an editor's space write is only a draft and production
//! (MCP `tools/call`) keeps running the approved version; the author's test run runs the draft
//! and records it; the approval screen is session-only, checks the shown hash and the role; the
//! MCP control plane has no way to approve.

use crate::api_support;

use std::collections::BTreeSet;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use api_support::{admin, approve_all, as_cookie, bearer, setup};

fn rpc_call(tool: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
           "params": {"name": tool, "arguments": {}}})
}

#[tokio::test]
async fn production_runs_the_approved_version_and_the_author_the_draft() -> Result<()> {
    let h = setup().await?;
    for (path, body) in [
        (
            "/api/scripts",
            json!({"slug": "answer", "scope": "space", "output_schema": {}, "source": "1", "access": "read"}),
        ),
        (
            "/api/endpoints",
            json!({"slug": "answers", "scope": "space", "items": [{"script": "answer"}]}),
        ),
    ] {
        let (status, resp) = admin(&h, Method::POST, path, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{path}: {resp:?}");
        assert_eq!(resp["pending"]["state"], json!("new"), "{resp:?}");
    }
    approve_all(&h).await;

    let token = h
        .stores
        .service_token()
        .mint(h.admin_id, "t".into(), None, BTreeSet::new(), false)
        .await?
        .plaintext;
    let call = |token: String| {
        let h = &h;
        async move {
            let (status, resp) = bearer(
                h,
                Method::POST,
                "/mcp/answers",
                &token,
                Some(rpc_call("answer")),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{resp:?}");
            resp["result"]["content"][0]["text"]
                .as_str()
                .map(str::to_owned)
        }
    };
    assert_eq!(call(token.clone()).await.as_deref(), Some("1"));

    // An editor's change is a draft: production still answers 1, the generation did not move.
    let (editor, editor_cookie) = h.cookie_for(&["member", "editor"]).await?;
    let generation = h.stores.meta().definitions_generation().await?;
    let (status, resp) = as_cookie(
        &h,
        &editor_cookie,
        Method::PUT,
        "/api/scripts/answer",
        Some(json!({"output_schema": {}, "source": "2", "access": "read"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp:?}");
    assert_eq!(resp["pending"]["state"], json!("modified"));
    assert_eq!(resp["pending"]["author"], json!(editor.to_string()));
    assert_eq!(resp["source"], json!("2"), "the view shows the draft");
    assert_eq!(call(token.clone()).await.as_deref(), Some("1"));
    assert_eq!(h.stores.meta().definitions_generation().await?, generation);

    // The author's test run runs the draft and says so; another editor may not run it.
    let (status, run) = as_cookie(
        &h,
        &editor_cookie,
        Method::POST,
        "/api/scripts/answer/test",
        Some(json!({"args": {}, "endpoint": "answers"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{run:?}");
    assert_eq!(run["value"], json!(2));
    let run_id: uuid::Uuid = run["run_id"].as_str().unwrap_or_default().parse()?;
    let (detail, _) = h
        .stores
        .run()
        .get(&switchyard::store::RunVisibility::All, run_id)
        .await?
        .expect("recorded");
    assert!(detail.draft);
    let pending_id = resp["pending"]["version_id"].clone();
    assert_eq!(detail.versions["script:answer"], pending_id);
    assert_eq!(
        detail.state_layer.map(|l| json!(l.to_string())),
        Some(pending_id)
    );

    let (_, other_cookie) = h.cookie_for(&["member", "editor"]).await?;
    let (status, _) = as_cookie(
        &h,
        &other_cookie,
        Method::POST,
        "/api/scripts/answer/test",
        Some(json!({"args": {}, "endpoint": "answers"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "only the author runs a draft"
    );

    // A production run records the approved versions.
    let runs = h
        .stores
        .run()
        .list_for_endpoint(
            &switchyard::store::RunVisibility::All,
            &"answers".parse()?,
            50,
        )
        .await?;
    let production = runs.iter().find(|r| r.id != run_id).expect("the MCP run");
    let (detail, _) = h
        .stores
        .run()
        .get(&switchyard::store::RunVisibility::All, production.id)
        .await?
        .expect("recorded");
    assert!(!detail.draft);
    assert_ne!(
        detail.versions["script:answer"],
        resp["pending"]["version_id"]
    );

    approve_all(&h).await;
    assert_eq!(call(token).await.as_deref(), Some("2"));
    h.db.teardown().await
}

#[tokio::test]
async fn the_approval_screen_is_session_only_and_checks_role_and_hash() -> Result<()> {
    let h = setup().await?;
    let (_, editor) = h.cookie_for(&["member", "editor"]).await?;
    let (_, approver) = h.cookie_for(&["member", "approver"]).await?;
    let (_, member) = h.cookie_for(&["member"]).await?;
    let (status, resp) = as_cookie(
        &h,
        &editor,
        Method::POST,
        "/api/scripts",
        Some(json!({"slug": "s", "scope": "space", "output_schema": {}, "source": "1"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{resp:?}");
    let (status, _) = as_cookie(
        &h,
        &member,
        Method::POST,
        "/api/scripts",
        Some(json!({"slug": "s2", "scope": "space", "output_schema": {}, "source": "1"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a member proposes nothing");
    let (status, resp) = as_cookie(
        &h,
        &approver,
        Method::POST,
        "/api/scripts",
        Some(json!({"slug": "s3", "scope": "space", "output_schema": {}, "source": "1"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "an approver does not write: {resp:?}"
    );

    let (status, sets) = as_cookie(&h, &member, Method::GET, "/api/changes", None).await;
    assert_eq!(status, StatusCode::OK, "every member reads the drafts");
    let version = sets["items"][0]["entries"][0]["version_id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let hash = sets["items"][0]["set_hash"].clone();
    let (status, detail) = as_cookie(
        &h,
        &member,
        Method::GET,
        &format!("/api/changes/{version}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["entries"][0]["pending"]["source"], json!("1"));

    let approve = format!("/api/changes/{version}/approve");
    let (status, _) = bearer(
        &h,
        Method::POST,
        &approve,
        &h.mcp_token,
        Some(json!({"set_hash": hash})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "never a token");
    let (status, _) = as_cookie(
        &h,
        &editor,
        Method::POST,
        &approve,
        Some(json!({"set_hash": hash})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "an editor does not approve");
    let (status, _) = as_cookie(
        &h,
        &approver,
        Method::POST,
        &approve,
        Some(json!({"set_hash": "stale"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "a moved set is refused");
    assert!(
        h.stores
            .script()
            .list_all(switchyard::model::Scope::Space)
            .await?
            .is_empty()
    );
    let (status, resp) = as_cookie(
        &h,
        &approver,
        Method::POST,
        &approve,
        Some(json!({"set_hash": hash})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp:?}");
    assert_eq!(
        h.stores
            .script()
            .list_all(switchyard::model::Scope::Space)
            .await?
            .len(),
        1
    );

    let (status, history) =
        as_cookie(&h, &member, Method::GET, "/api/versions/script/s", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(history[0]["status"], json!("approved"));

    // A delete is a tombstone until approved.
    let (status, _) = as_cookie(&h, &editor, Method::DELETE, "/api/scripts/s", None).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let (_, view) = as_cookie(&h, &member, Method::GET, "/api/scripts/s", None).await;
    assert_eq!(view["pending"]["state"], json!("deleted"));
    approve_all(&h).await;
    let (status, _) = as_cookie(&h, &member, Method::GET, "/api/scripts/s", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The MCP control plane offers no way to decide a change set.
    let control = h
        .stores
        .service_token()
        .mint(h.admin_id, "cp".into(), None, BTreeSet::new(), true)
        .await?
        .plaintext;
    let (status, tools) = bearer(
        &h,
        Method::POST,
        "/mcp",
        &control,
        Some(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{tools:?}");
    // Tool names only: descriptions may well mention an approver.
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .map(|t| t.iter().filter_map(|t| t["name"].as_str()).collect())
        .unwrap_or_default();
    assert!(names.contains(&"script.create"), "{names:?}");
    assert!(
        !names
            .iter()
            .any(|n| n.contains("approve") || n.contains("reject")),
        "{names:?}"
    );
    h.db.teardown().await
}
