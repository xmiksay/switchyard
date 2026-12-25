//! Roadmap 2d "Hotovo": an endpoint's ceiling and aliases hold when a script calls it with
//! `endpoint()` too. O1: an approved space script's manifest is definer rights; a personal script
//! reaching a space endpoint needs its owner's `call`; a draft follows B1. Skipped without
//! `TEST_DATABASE_URL`.

mod common;
mod fixture;
mod nested_support;

use std::collections::BTreeSet;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use switchyard::model::{Budgets, EndpointItem, Param, ParamLocation, ParamType, Scope, ScriptDef};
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

/// Endpoint `bm` exposing script `three` (three upstream calls), and endpoint `am-<max>` exposing
/// script `via-bm-<max>` — `endpoint("bm", "three", ..)` under `max_calls = max`.
async fn shared_budget_world(w: &World, maxes: &[u32]) -> Result<()> {
    let three = ScriptDef {
        scope: Scope::Space,
        slug: slug("three"),
        source: "api(\"svc-inst\", \"get-item\", #{ id: id }).await?;\n\
                 api(\"svc-inst\", \"get-item\", #{ id: id }).await?;\n\
                 api(\"svc-inst\", \"get-item\", #{ id: id }).await?;\n\
                 #{ n: 3 }"
            .to_owned(),
        params: vec![Param {
            name: "id".to_owned(),
            location: ParamLocation::Local,
            ty: ParamType::String,
            required: true,
            default: None,
            fixed: None,
            enum_values: None,
            description: None,
            position: 0,
        }],
        instances: BTreeSet::from([slug("svc-inst")]),
        endpoints: BTreeSet::new(),
        commands: BTreeSet::new(),
        agents: Default::default(),
        budgets: Budgets::default(),
        description: None,
    };
    let bm = endpoint(
        Scope::Space,
        "bm",
        vec![EndpointItem::Script(slug("three"))],
    );
    let mut defs = vec![
        common::versions::script(&three),
        common::versions::endpoint(&bm),
    ];
    for max in maxes {
        let mut via = endpoint_script(Scope::Space, &format!("via-bm-{max}"), "bm");
        via.budgets.max_calls = Some(*max);
        let am = endpoint(
            Scope::Space,
            &format!("am-{max}"),
            vec![EndpointItem::Script(via.slug.clone())],
        );
        defs.push(common::versions::script(&via));
        defs.push(common::versions::endpoint(&am));
    }
    common::versions::put(&w.stores, w.admin_id, defs).await
}

#[tokio::test]
async fn an_endpoint_call_shares_the_callers_budget() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    shared_budget_world(&w, &[2, 4]).await?;
    let (_, token) = w.user_token(&["member", "admin"]).await?;

    // max_calls 2: endpoint() takes one, the child is left one and trips on its second call.
    let before = w.fixture.seen().len();
    let tight = via(&w, &token, "am-2", "via-bm-2", "three").await;
    assert_eq!(tight["err"]["kind"], json!("run_failed"), "{tight:?}");
    // The child script's `?` turned its refused call into a script failure naming the budget.
    let message = tight["err"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("budget exceeded (calls)"), "{tight:?}");
    assert_eq!(
        w.fixture.seen().len(),
        before + 1,
        "one upstream call went out"
    );
    let parent = &w.runs_of("am-2").await?[0];
    assert_eq!(parent.calls_made, 2, "endpoint() plus the child's one call");

    // max_calls 4: endpoint() plus the child's three calls fit exactly, and all land on the parent.
    let roomy = via(&w, &token, "am-4", "via-bm-4", "three").await;
    assert_eq!(roomy["ok"], json!({"n": 3}), "{roomy:?}");
    let parent = &w.runs_of("am-4").await?[0];
    assert_eq!(parent.calls_made, 4);
    assert!(
        parent.bytes_in > 0,
        "the child's response bytes are charged too"
    );
    let child = &w.runs_of("bm").await?[0];
    assert_eq!(child.parent_run_id, Some(parent.id));
    assert_eq!(child.calls_made, 3);
    w.db.teardown().await
}
