//! Issue #52, more rules: the ceiling holds for a nested endpoint's tools (a `write` tool of a
//! nested endpoint is no tool of a `read` parent — plan, `tools/list`, `tools/call`, an alias over
//! it), a run of a `read` script reaches no `write` tool through `endpoint()` and starts or feeds
//! no agent, flipping a space script's access is a reviewed change, and OpenAPI carries `x-access`.

use crate::common::versions;
use crate::declared_access::run_script;
use crate::nested_support::{self, World, endpoint, endpoint_script, slug};
use crate::trigger_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use std::collections::BTreeSet;

use switchyard::model::{Access, AliasTarget, EndpointItem, Scope};

/// Endpoint `wb` (ceiling `write`) listing `svc-inst`: `get-item`, `slow-item` (read) and
/// `put-item` (write).
async fn write_endpoint(w: &World) -> Result<()> {
    let mut wb = endpoint(
        Scope::Space,
        "wb",
        vec![EndpointItem::Instance(slug("svc-inst"))],
    );
    wb.write_ceiling = Access::Write;
    versions::put(&w.stores, w.admin_id, vec![versions::endpoint(&wb)]).await
}

fn names(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

#[tokio::test]
async fn a_read_endpoint_offers_only_the_read_tools_of_a_write_endpoint_it_nests() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    write_endpoint(&w).await?;
    let rn = endpoint(Scope::Space, "rn", vec![EndpointItem::Endpoint(slug("wb"))]);
    versions::put(&w.stores, w.admin_id, vec![versions::endpoint(&rn)]).await?;

    let plan = switchyard::resolve::build_plan(&w.stores, Scope::Space, &slug("rn")).await?;
    let planned: BTreeSet<String> = plan.tools.iter().map(|t| t.name.clone()).collect();
    assert_eq!(planned, names(&["get-item", "slow-item"]));

    let (_, token) = w.user_token(&["member", "endpoint.rn.call"]).await?;
    assert_eq!(
        w.tools(&token, "rn").await,
        Some(names(&["get-item", "slow-item"]))
    );
    let before = w.fixture.seen().len();
    let response = w.call_tool(&token, "rn", "put-item", json!({})).await;
    assert_eq!(response["error"]["code"], json!(-32602), "{response:?}");
    assert_eq!(w.fixture.seen().len(), before, "no request went out");

    // An alias over the dropped tool is a dead name, as over a method above the ceiling.
    let mut aliased = endpoint(
        Scope::Space,
        "rn2",
        vec![EndpointItem::Endpoint(slug("wb"))],
    );
    aliased.aliases.insert(
        "put".to_owned(),
        AliasTarget::EndpointTool {
            endpoint: slug("wb"),
            tool: "put-item".to_owned(),
        },
    );
    let err = versions::propose(&w.stores, w.admin_id, vec![versions::endpoint(&aliased)])
        .await
        .expect_err("an alias over a tool above the ceiling");
    assert!(err.to_string().contains(r#"alias "put""#), "{err}");
    w.db.teardown().await
}

#[tokio::test]
async fn a_read_script_reaches_no_write_tool_and_no_agent() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    write_endpoint(&w).await?;
    let mut agents = trigger_support::script(
        Scope::Space,
        "agents",
        r#"#{
            start: match agent("bot", #{}).await { Ok(v) => v, Err(e) => e },
            send: match agent_send("00000000-0000-0000-0000-000000000000", "hi").await { Ok(v) => v, Err(e) => e },
        }"#,
        &[],
        &[],
    );
    agents.access = Access::Read;
    versions::put(
        &w.stores,
        w.admin_id,
        vec![
            versions::script(&endpoint_script(Scope::Space, "via-wb", "wb")),
            versions::script(&agents),
        ],
    )
    .await?;

    // `endpoint()`: a read tool of the write endpoint is fine, its write tool is not.
    let read = run_script(&w, "via-wb", json!({"tool": "get-item"})).await?;
    let read = read.value.expect("a value");
    assert_eq!(read["ok"], json!({"id": "1", "title": "One"}), "{read:?}");
    let before = w.fixture.seen().len();
    let write = run_script(&w, "via-wb", json!({"tool": "put-item"})).await?;
    let write = write.value.expect("a value");
    assert_eq!(write["err"]["kind"], json!("not_declared"), "{write:?}");
    assert_eq!(w.fixture.seen().len(), before, "no request went out");

    // `agent()` and `agent_send()`: always a write, refused before the manifest is even read.
    let value = run_script(&w, "agents", json!({}))
        .await?
        .value
        .expect("a value");
    for op in ["start", "send"] {
        assert_eq!(value[op]["kind"], json!("not_declared"), "{op}: {value:?}");
        assert!(
            value[op].to_string().contains("declared read"),
            "{op}: {value:?}"
        );
    }
    w.db.teardown().await
}

#[tokio::test]
async fn flipping_a_space_scripts_access_is_a_reviewed_change() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    let mut s = trigger_support::script(Scope::Space, "flip", "1", &[], &[]);
    versions::put(&w.stores, w.admin_id, vec![versions::script(&s)]).await?;
    s.access = Access::Read;
    versions::propose(&w.stores, w.admin_id, vec![versions::script(&s)]).await?;
    let sets = switchyard::versioning::change_sets(&w.stores).await?;
    let entry = sets
        .iter()
        .flat_map(|set| &set.entries)
        .find(|e| e.pending.slug == slug("flip"))
        .expect("a pending version of the script");
    let approved = entry.approved.as_ref().expect("the approved version");
    assert_eq!(entry.pending.content["access"], json!("read"));
    assert!(
        approved.content.get("access").is_none(),
        "write is not written"
    );
    assert_ne!(entry.pending.hash, approved.hash);
    w.db.teardown().await
}

#[tokio::test]
async fn openapi_carries_each_operations_declared_access() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    write_endpoint(&w).await?;
    let (_, token) = w.user_token(&["member", "endpoint.wb.call"]).await?;
    let (status, doc) = w
        .json(
            Method::GET,
            "/api/v1/wb/openapi.json",
            Some(&token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{doc:?}");
    let access =
        |tool: &str| -> Value { doc["paths"][format!("/wb/{tool}")]["post"]["x-access"].clone() };
    assert_eq!(access("get-item"), json!("read"));
    assert_eq!(access("put-item"), json!("write"));
    w.db.teardown().await
}
