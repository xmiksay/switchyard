//! Roadmap 2d "Hotovo": an endpoint's ceiling and aliases hold when a script calls it with
//! `endpoint()` too. O1: an approved space script's manifest is definer rights; a personal script
//! reaching a space endpoint needs its owner's `call`; a draft follows B1. Skipped without
//! `TEST_DATABASE_URL`.

mod common;
mod fixture;
mod nested_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use switchyard::model::{EndpointItem, Scope};
use switchyard::store::RunChannel;

use nested_support::{World, endpoint, endpoint_script, slug, tool_value, world};

async fn via(w: &World, token: &str, endpoint: &str, script: &str, tool: &str) -> Value {
    let response = w
        .call_tool(token, endpoint, script, json!({"tool": tool}))
        .await;
    assert!(response["result"].is_object(), "{response:?}");
    tool_value(&response)
}

#[tokio::test]
async fn endpoint_calls_keep_bs_aliases_and_ceiling() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    // O1: calling A is enough — the approved script's manifest carries the right to B.
    let (_, token) = w.user_token(&["member", "endpoint.a.call"]).await?;

    let ok = via(&w, &token, "a", "via-b", "fetch").await;
    assert_eq!(ok["ok"], json!({"id": "1", "title": "One"}), "{ok:?}");
    let child = &w.runs_of("b").await?[0];
    assert_eq!(child.channel, RunChannel::Script);
    assert_eq!(child.tool_name, "fetch");
    let parent = &w.runs_of("a").await?[0];
    assert_eq!(child.parent_run_id, Some(parent.id));

    // The aliased method is not reachable under its own name.
    let renamed = via(&w, &token, "a", "via-b", "get-item").await;
    assert_eq!(renamed["err"]["kind"], json!("unknown_tool"), "{renamed:?}");

    // A write method above B's read ceiling is no tool of B: nothing reaches the upstream.
    let before = w.fixture.seen().len();
    let write = via(&w, &token, "a", "via-b", "put-item").await;
    assert_eq!(write["err"]["kind"], json!("unknown_tool"), "{write:?}");
    assert_eq!(w.fixture.seen().len(), before, "no request went out");
    w.db.teardown().await
}

#[tokio::test]
async fn an_endpoint_outside_the_manifest_is_not_declared() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    // `stray` names c in its source but its manifest lists only b.
    let mut stray = endpoint_script(Scope::Space, "stray", "b");
    stray.source = stray.source.replace("endpoint(\"b\"", "endpoint(\"c\"");
    let c = endpoint(
        Scope::Space,
        "c",
        vec![EndpointItem::Instance(slug("svc-inst"))],
    );
    let host = endpoint(
        Scope::Space,
        "host",
        vec![EndpointItem::Script(slug("stray"))],
    );
    common::versions::put(
        &w.stores,
        w.admin_id,
        vec![
            common::versions::endpoint(&c),
            common::versions::script(&stray),
            common::versions::endpoint(&host),
        ],
    )
    .await?;
    let (_, token) = w.user_token(&["member", "endpoint.host.call"]).await?;
    let refused = via(&w, &token, "host", "stray", "get-item").await;
    assert_eq!(refused["err"]["kind"], json!("not_declared"), "{refused:?}");
    w.db.teardown().await
}

#[tokio::test]
async fn a_personal_script_reaches_a_space_endpoint_only_with_its_owners_call() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    for (perms, suffix, allowed) in [
        (vec!["member"], "without", false),
        (vec!["member", "endpoint.b.call"], "with", true),
    ] {
        let (user, token) = w.user_token(&perms).await?;
        let script = format!("mine-{suffix}");
        let host = format!("host-{suffix}");
        w.stores
            .script()
            .create(
                &endpoint_script(Scope::User(user), &script, "b"),
                &Default::default(),
            )
            .await?;
        w.stores
            .endpoint()
            .create(&endpoint(
                Scope::User(user),
                &host,
                vec![EndpointItem::Script(slug(&script))],
            ))
            .await?;
        let out = via(&w, &token, &host, &script, "fetch").await;
        if allowed {
            assert_eq!(out["ok"], json!({"id": "1", "title": "One"}), "{out:?}");
        } else {
            assert_eq!(out["err"]["kind"], json!("endpoint_denied"), "{out:?}");
        }
    }
    w.db.teardown().await
}

#[tokio::test]
async fn a_draft_calls_an_approved_endpoint_only_as_its_author_could() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    for (perms, allowed) in [
        (vec!["member", "editor"], false),
        (vec!["member", "editor", "endpoint.b.call"], true),
    ] {
        let (_, cookie) = w.cookie(&perms).await?;
        // The editor's draft of via-b: a pending version they authored.
        let draft = endpoint_script(Scope::Space, "via-b", "b");
        let body = json!({
            "source": draft.source,
            "params": [{"name": "tool", "location": "local", "type": "string",
                        "required": true, "position": 0}],
            "endpoints": ["b"],
            "description": format!("draft by {perms:?}"),
        });
        let (status, body) = w
            .json(
                Method::PUT,
                "/api/scripts/via-b",
                None,
                Some(&cookie),
                Some(body),
            )
            .await;
        assert!(status.is_success(), "{status}: {body:?}");
        let (status, run) = w
            .json(
                Method::POST,
                "/api/scripts/via-b/test",
                None,
                Some(&cookie),
                Some(json!({"endpoint": "a", "args": {"tool": "fetch"}})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{run:?}");
        let value = &run["value"];
        if allowed {
            assert_eq!(value["ok"], json!({"id": "1", "title": "One"}), "{run:?}");
        } else {
            assert_eq!(value["err"]["kind"], json!("draft_call_denied"), "{run:?}");
        }
    }
    w.db.teardown().await
}
