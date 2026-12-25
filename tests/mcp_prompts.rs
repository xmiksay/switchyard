//! Skills on an endpoint are its MCP prompts (roadmap Fáze 7): `initialize` announces them,
//! `prompts/list` names them, `prompts/get` returns `SKILL.md` and its files — to whoever may
//! call the endpoint, and to nobody else. Skipped without `TEST_DATABASE_URL`.

mod agent_support;
mod command_support;
mod common;
mod fixture;
mod nested_support;
mod trigger_support;

use anyhow::Result;
use axum::http::Method;
use serde_json::json;

use common::versions;
use nested_support::{endpoint, slug};
use switchyard::model::{EndpointItem, Scope};

#[tokio::test]
async fn skills_are_prompts_of_their_endpoint() -> Result<()> {
    let Some(w) = agent_support::world().await? else {
        return Ok(());
    };
    let ep = endpoint(
        Scope::Space,
        "guides",
        vec![EndpointItem::Skill(slug("review-pr"))],
    );
    versions::put(&w.stores, w.admin_id, vec![versions::endpoint(&ep)]).await?;
    let (_, token) = w.user_token(&["member", "endpoint.guides.call"]).await?;
    let init = w.rpc(&token, "guides", "initialize", json!({})).await;
    assert!(
        init["result"]["capabilities"]["prompts"].is_object(),
        "{init:?}"
    );
    let list = w.rpc(&token, "guides", "prompts/list", json!({})).await;
    assert_eq!(
        list["result"]["prompts"],
        json!([{"name": "review-pr", "description": "Review a pull request."}])
    );
    let got = w
        .rpc(
            &token,
            "guides",
            "prompts/get",
            json!({"name": "review-pr"}),
        )
        .await;
    let text = got["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(
        text.starts_with("Check the diff.") && text.contains("- [ ] tests"),
        "{got:?}"
    );
    let tools = w.tools(&token, "guides").await.unwrap_or_default();
    assert!(tools.is_empty(), "a skill is no tool: {tools:?}");

    let (_, stranger) = w.user_token(&["member"]).await?;
    let (_, refused) = w
        .json(
            Method::POST,
            "/mcp/guides",
            Some(&stranger),
            None,
            Some(json!({"jsonrpc": "2.0", "id": 1, "method": "prompts/list"})),
        )
        .await;
    assert!(refused["error"].is_object(), "{refused:?}");
    w.db.teardown().await
}
