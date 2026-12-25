//! Agents and rights (roadmap Fáze 7, Rozhodnutí 7): an agent has no user's rights — one reaching
//! a delegated instance, even only through an endpoint, cannot be approved; a draft agent runs on
//! a space runner only for an approver/admin author (an editor has the preview); a personal agent
//! runs only on its owner's runners. Skipped without `TEST_DATABASE_URL`.

mod agent_support;
mod command_support;
mod common;
mod fixture;
mod nested_support;
mod trigger_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::json;

use common::versions;
use nested_support::{endpoint, service, slug};
use switchyard::model::{
    Authorization, AuthorizationKind, DelegatedFlow, EndpointItem, Instance, Origin, Scope,
};

#[tokio::test]
async fn an_agent_reaching_a_delegated_instance_is_never_approved() -> Result<()> {
    let Some(w) = agent_support::world().await? else {
        return Ok(());
    };
    let svc = service(&w.fixture)?;
    let auth = Authorization {
        scope: Scope::Space,
        slug: slug("obo"),
        kind: AuthorizationKind::Delegated(DelegatedFlow::Obo),
        credential: None,
        header_name: "Authorization".into(),
        value_template: "Bearer {token}".into(),
        placement: Default::default(),
        expires_at: None,
        revoked_at: None,
    };
    let inst = Instance {
        scope: Scope::Space,
        slug: slug("deleg-inst"),
        service_slug: Some(svc.slug.clone()),
        authorization: Some(slug("obo")),
        scopes: vec!["api://x/.default".into()],
        audience: None,
        bound_origin: Origin::of(&svc.base_url)?,
    };
    let d = endpoint(
        Scope::Space,
        "d",
        vec![EndpointItem::Instance(slug("deleg-inst"))],
    );
    // `outer` reaches it only by nesting `d`.
    let outer = endpoint(
        Scope::Space,
        "outer",
        vec![EndpointItem::Endpoint(slug("d"))],
    );
    versions::put(
        &w.stores,
        w.admin_id,
        vec![
            versions::authorization(&auth),
            versions::instance(&inst),
            versions::endpoint(&d),
            versions::endpoint(&outer),
        ],
    )
    .await?;
    let mut spec = agent_support::reviewer();
    spec.endpoints = ["outer".to_owned()].into();
    spec.allowed_tools = vec!["Read".into()];
    let refused = versions::put(&w.stores, w.admin_id, vec![versions::agent("leaky", &spec)]).await;
    let message = format!("{:#}", refused.expect_err("approval refuses it"));
    assert!(message.contains("delegated"), "{message}");
    w.db.teardown().await
}

#[tokio::test]
async fn a_draft_agent_runs_only_for_an_approver_author() -> Result<()> {
    let Some(w) = agent_support::world().await? else {
        return Ok(());
    };
    let mut body = serde_json::to_value(agent_support::reviewer())?;
    body["slug"] = json!("drafty");
    body["scope"] = json!("space");
    let (editor_id, editor) = w.cookie(&["member", "editor"]).await?;
    let _ = editor_id;
    let (status, created) = w
        .json(
            Method::POST,
            "/api/agents",
            None,
            Some(&editor),
            Some(body.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created:?}");
    let args = json!({"vars": {"scenario": "success", "extra": "mcp:cmds/echo-tok"}});
    let (status, _) = w
        .json(
            Method::POST,
            "/api/agents/drafty/test",
            None,
            Some(&editor),
            Some(args.clone()),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "an editor author has the preview only"
    );
    let (status, preview) = w
        .json(
            Method::POST,
            "/api/agents/drafty/preview",
            None,
            Some(&editor),
            Some(args.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        preview["prompt"]
            .as_str()
            .unwrap_or_default()
            .contains("scenario:success")
    );
    assert_eq!(preview["env"]["SY_RUN_TOKEN"], json!("***"));

    // Never approved: the run token's reach comes from the run, not a live agent row.
    let (_, approver) = w.cookie(&["member", "editor", "approver"]).await?;
    body["slug"] = json!("drafty2");
    let (status, _) = w
        .json(
            Method::POST,
            "/api/agents",
            None,
            Some(&approver),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, ran) = w
        .json(
            Method::POST,
            "/api/agents/drafty2/test",
            None,
            Some(&approver),
            Some(args),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{ran:?}");
    assert_eq!(ran["draft"], json!(true));
    assert_eq!(ran["status"], json!("succeeded"), "{ran:?}");
    let stderr = ran["exec"]["stderr"].as_str().unwrap_or_default();
    assert!(
        stderr.contains("from agent"),
        "the draft's MCP call failed: {stderr}"
    );
    w.db.teardown().await
}
