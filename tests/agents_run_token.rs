//! An agent's run token (roadmap Fáze 7): the agent calls its endpoints over MCP with it, each
//! call a child run of the agent's; the token works only while the run is dispatched or running,
//! only on `/mcp/{endpoint}` of the agent's endpoints — never `/api/v1`, the control plane or any
//! other endpoint — and is refused once the run ended. Skipped without `TEST_DATABASE_URL`.

mod agent_support;
mod command_support;
mod common;
mod fixture;
mod nested_support;
mod trigger_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use sea_orm::{ConnectionTrait, Statement};
use serde_json::json;
use switchyard::store::{RunCallerKind, RunVisibility};

#[tokio::test]
async fn the_agent_calls_its_endpoint_as_a_child_run() -> Result<()> {
    let Some(w) = agent_support::world().await? else {
        return Ok(());
    };
    let cookie = w.admin_cookie.clone();
    let (_, body) = agent_support::test_run(
        &w,
        &cookie,
        "reviewer",
        json!({"vars": {"scenario": "success", "extra": "mcp:cmds/echo-tok"}}),
    )
    .await;
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    let stderr = body["exec"]["stderr"].as_str().unwrap_or_default();
    assert!(
        stderr.contains("from agent"),
        "the MCP call failed: {stderr}"
    );
    let run_id = body["run_id"].as_str().unwrap_or_default().parse()?;
    let children = w.stores.run().children(&RunVisibility::All, run_id).await?;
    assert_eq!(children.len(), 1, "{children:?}");
    assert_eq!(children[0].tool_name, "echo-tok");
    let (child, _) = w
        .stores
        .run()
        .get(&RunVisibility::All, children[0].id)
        .await?
        .expect("child");
    assert_eq!(child.caller_kind, RunCallerKind::RunToken);
    w.db.teardown().await
}

#[tokio::test]
async fn the_token_reaches_only_the_agents_endpoints_while_it_runs() -> Result<()> {
    let Some(w) = agent_support::world().await? else {
        return Ok(());
    };
    let cookie = w.admin_cookie.clone();
    let (_, body) = agent_support::test_run(
        &w,
        &cookie,
        "reviewer",
        json!({"vars": {"scenario": "success"}}),
    )
    .await;
    let run_id: uuid::Uuid = body["run_id"].as_str().unwrap_or_default().parse()?;
    // The real token lived only in the runner's environment; plant a known one on the run.
    let token = switchyard::runtime::agent::mint_run_token();
    let hash = {
        use sha2::{Digest, Sha256};
        Sha256::digest(token.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    w.stores.run().set_run_token(run_id, &hash).await?;
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}});
    let mcp = |path: &'static str| {
        let (w, token, list) = (&w, token.clone(), list.clone());
        async move {
            let (status, body) = w
                .json(Method::POST, path, Some(&token), None, Some(list))
                .await;
            // A refusal is the same JSON-RPC error as a missing endpoint, or a 4xx.
            if status == StatusCode::OK && body.get("error").is_some() {
                StatusCode::NOT_FOUND
            } else {
                status
            }
        }
    };
    assert_eq!(
        mcp("/mcp/cmds").await,
        StatusCode::UNAUTHORIZED,
        "the run has ended"
    );

    w.db.conn
        .execute(Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "UPDATE runs SET status = 'running', finished_at = NULL, outcome = NULL WHERE id = $1",
            [run_id.into()],
        ))
        .await?;
    assert_eq!(mcp("/mcp/cmds").await, StatusCode::OK);
    assert_ne!(
        mcp("/mcp/a").await,
        StatusCode::OK,
        "not one of the agent's endpoints"
    );
    assert_ne!(mcp("/mcp").await, StatusCode::OK, "never the control plane");
    let (status, _) = w
        .json(
            Method::POST,
            "/api/v1/cmds/echo-tok?wait=5",
            Some(&token),
            None,
            Some(json!({"msg": "x"})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "never the HTTP API");
    w.db.teardown().await
}
