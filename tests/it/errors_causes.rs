//! What the Errors section (#67) names as a failed run's cause, and what it leaves out: a run's
//! own failure is a run-level entry of `runs.errors` that wins over a call the script tolerated
//! (`api_try`), and a session started by a test (an agent's, or a test script's `agent()`) stays
//! a test however it is continued.

use std::collections::BTreeSet;
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use switchyard::model::{Budgets, EndpointItem, Scope};
use switchyard::store::RunChannel;

use crate::agent_support::{self, session};
use crate::api_script_errors::seed;
use crate::api_support::{bearer, setup};
use crate::common::versions;
use crate::errors_state::get;
use crate::fixture::{Behavior, Fixture};
use crate::nested_support::{World, slug};
use crate::trigger_support;

#[tokio::test]
async fn a_failed_script_shows_its_own_error_not_a_tolerated_call() -> Result<()> {
    let h = setup().await?;
    let fixture = Fixture::start().await;
    fixture.set("/items/1", Behavior::Status(500));
    let source = r#"
        let _tolerated = api_try("svc-inst", "get-item", #{ "id": "1" }).await?;
        Err("gave up after the upstream failed")
    "#;
    seed(&h, &fixture, source, Budgets::default()).await?;
    let token = h
        .stores
        .service_token()
        .mint(
            h.admin_id,
            "causes".to_owned(),
            None,
            BTreeSet::new(),
            false,
        )
        .await?;
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "probe", "arguments": {}}});
    let (status, resp) = bearer(&h, Method::POST, "/mcp/ep", &token.plaintext, Some(call)).await;
    assert_eq!(status, StatusCode::OK, "{resp:?}");
    assert_eq!(resp["result"]["isError"], json!(true), "{resp:?}");

    let page = get(&h, &h.admin_cookie, "/api/errors/events").await;
    let items = page["items"].as_array().context("items")?;
    assert_eq!(items.len(), 1, "{page:#}");
    let event = &items[0];
    assert_eq!(event["subject"], "probe", "{event:#}");
    assert_eq!(event["code"], "runtime", "{event:#}");
    let message = event["message"].as_str().unwrap_or_default();
    assert!(message.contains("gave up"), "{event:#}");
    assert!(
        !message.contains("500"),
        "the tolerated call is not the cause: {event:#}"
    );

    // The run keeps both: the tolerated call as an item, its own failure once, run-level.
    let run_id = event["run_id"].as_str().context("run_id")?.parse()?;
    let (detail, _) = h
        .stores
        .run()
        .get(&switchyard::store::RunVisibility::All, run_id)
        .await?
        .context("the run")?;
    let errors = detail.errors.context("errors")?;
    let errors = errors.as_array().context("an array")?;
    assert_eq!(errors.len(), 2, "{errors:#?}");
    assert_eq!(errors[0]["error"]["status"], json!(500));
    let run_level: Vec<&Value> = errors.iter().filter(|e| e.get("index").is_none()).collect();
    assert_eq!(run_level.len(), 1, "{errors:#?}");
    assert_eq!(run_level[0]["kind"], json!("runtime"));
    h.db.teardown().await
}

/// Starts `chatty` (a test when `test`) and fails its continuation ([`fail_continuation`]).
async fn failed_continuation(w: &World, test: bool) -> Result<Value> {
    let id = if test {
        let (status, body) = w
            .json(
                Method::POST,
                "/api/agents/chatty/test",
                None,
                Some(&w.admin_cookie),
                Some(json!({"vars": {"scenario": "turn", "extra": ""}})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body:?}");
        body["session_id"]
            .as_str()
            .context("session_id")?
            .to_owned()
    } else {
        session::start(w, &w.admin_cookie, "turn", "").await?
    };
    fail_continuation(w, &id).await
}

/// Waits for session `id`'s first turn, ends it, loses its workspace and continues it from the
/// UI: the continuation fails `session_gone`. Its run.
async fn fail_continuation(w: &World, id: &str) -> Result<Value> {
    session::wait(w, id, session::turns(1)).await?;
    session::stop(w, &w.admin_cookie, id).await;
    session::wait(w, id, session::ended).await?;
    std::fs::remove_dir_all(session::workspace(id).context("the session's workspace")?)?;
    let (status, sent) = session::send(w, &w.admin_cookie, id, "hello?").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{sent:?}");
    let next = sent["run_id"].as_str().context("run_id")?.to_owned();
    let v = session::wait(w, id, |v| {
        session::ended(v) && v["current_run_id"] == json!(next)
    })
    .await?;
    assert_eq!(v["ended_by"], json!("session_gone"), "{v:#}");
    session::run_gone(w, &next).await?;
    session::run(w, &next).await
}

async fn events(w: &World) -> Value {
    let (status, page) = w
        .json(
            Method::GET,
            "/api/errors/events",
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{page:?}");
    page
}

async fn count(w: &World) -> Value {
    let (status, count) = w
        .json(
            Method::GET,
            "/api/errors/count",
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{count:?}");
    count
}

/// `run` failed and is no error: not listed, not counted.
async fn assert_no_error(w: &World, run: &Value) {
    assert_eq!(run["status"], json!("failed"), "{run:#}");
    let page = events(w).await;
    assert_eq!(page["total"], json!(0), "{page:#}");
    let count = count(w).await;
    assert_eq!(count["events"], json!(0), "{count:#}");
    assert_eq!(count["kinds"]["agent"]["events"], json!(0), "{count:#}");
}

/// `run` is listed once with `code`, and counted: the badges count what the list holds.
async fn assert_one_error(w: &World, run: &Value, code: &str) {
    let page = events(w).await;
    let listed = page["items"].as_array().into_iter().flatten();
    let listed: Vec<&Value> = listed.filter(|e| e["run_id"] == run["id"]).collect();
    assert_eq!(listed.len(), 1, "{page:#}");
    assert_eq!(listed[0]["code"], json!(code), "{page:#}");
    let count = count(w).await;
    assert_eq!(count["events"], page["total"], "{count:#}");
    assert_eq!(
        count["kinds"]["agent"]["events"], page["total"],
        "{count:#}"
    );
}

#[tokio::test]
async fn a_continued_test_session_is_still_a_test() -> Result<()> {
    let w = agent_support::world().await?;
    let run = failed_continuation(&w, true).await?;
    // The continuation keeps its sender's channel; its session's first run makes it a try.
    assert_eq!(run["channel"], json!("http"), "{run:#}");
    assert_no_error(&w, &run).await;

    // The same failure in a session that is no test is an error.
    let run = failed_continuation(&w, false).await?;
    assert_eq!(run["channel"], json!("http"), "{run:#}");
    assert_one_error(&w, &run, "session_gone").await;
    w.db.teardown().await
}

const STARTER: &str = r#"
agent("chatty", #{ vars: #{ scenario: "turn", extra: "" } }).await
"#;

/// Runs the space script `starter` on `channel`: its `agent()` starts a `chatty` session. The id.
async fn start_by_script(w: &World, channel: RunChannel) -> Result<String> {
    let item = EndpointItem::Script(slug("starter"));
    let plan = switchyard::resolve::build_package_plan(&w.stores, Scope::Space, &item).await?;
    let spec = switchyard::runtime::RunSpec {
        plan: Arc::new(plan),
        tool: "starter".into(),
        args: json!({}),
        who: switchyard::authz::Principal::cli(),
        caller: switchyard::store::RunCaller {
            kind: switchyard::store::RunCallerKind::Cli,
            id: "cli".into(),
            user_id: None,
            token_id: None,
        },
        delegation: switchyard::credential::Delegation::None,
        channel,
        parent: None,
        trigger: None,
    };
    let result = w.state.executor().run(spec).await?;
    let value = result.value.unwrap_or(Value::Null);
    Ok(value.as_str().context("a session id")?.to_owned())
}

#[tokio::test]
async fn a_session_a_test_script_started_is_a_test() -> Result<()> {
    let w = agent_support::world().await?;
    let mut starter = trigger_support::script(Scope::Space, "starter", STARTER, &[], &[]);
    starter.agents = BTreeSet::from([slug("chatty")]);
    versions::put(&w.stores, w.admin_id, vec![versions::script(&starter)]).await?;

    // Started by a test run of the script: its first run is the test's child, every
    // continuation a try.
    let id = start_by_script(&w, RunChannel::Test).await?;
    let run = fail_continuation(&w, &id).await?;
    assert_eq!(run["channel"], json!("http"), "{run:#}");
    assert_no_error(&w, &run).await;

    // Started by a real run of the same script: the failed continuation is an error.
    let id = start_by_script(&w, RunChannel::Cli).await?;
    let run = fail_continuation(&w, &id).await?;
    assert_one_error(&w, &run, "session_gone").await;
    w.db.teardown().await
}

#[tokio::test]
async fn a_nested_tools_parent_run_names_the_childs_error() -> Result<()> {
    let w = crate::nested_support::world(&[]).await?;
    w.fixture.set("/items/2", Behavior::Status(500));
    let (_, token) = w.user_token(&["member", "endpoint.a.call"]).await?;
    let response = w.call_tool(&token, "a", "fetch", json!({"id": "2"})).await;
    assert_eq!(response["result"]["isError"], json!(true), "{response:?}");

    // The parent (A handing over to B) and the child (B's call) are both listed, and the
    // parent's run-level entry names the child's error, not `null` (#88).
    let page = events(&w).await;
    let items = page["items"].as_array().context("items")?;
    assert_eq!(items.len(), 2, "{page:#}");
    for event in items {
        assert_eq!(event["code"], json!("http_status"), "{event:#}");
    }
    let parent = items
        .iter()
        .find(|e| e.get("parent_run_id").is_none_or(Value::is_null))
        .context("the parent run")?;
    assert_eq!(parent["endpoint_slug"], json!("a"), "{parent:#}");
    w.db.teardown().await
}

#[tokio::test]
async fn a_nested_scripts_schema_violation_is_its_parents_cause() -> Result<()> {
    let w = crate::nested_support::world(&[]).await?;
    let mut bad = crate::nested_support::endpoint_script(Scope::Space, "bad", "b");
    bad.source = "#{ y: 1 }".into();
    bad.output_schema = json!({"type": "object", "required": ["x"]});
    bad.params = Vec::new();
    bad.endpoints = BTreeSet::new();
    let c =
        crate::nested_support::endpoint(Scope::Space, "c", vec![EndpointItem::Script(slug("bad"))]);
    let d =
        crate::nested_support::endpoint(Scope::Space, "d", vec![EndpointItem::Endpoint(slug("c"))]);
    let defs = vec![
        versions::script(&bad),
        versions::endpoint(&c),
        versions::endpoint(&d),
    ];
    versions::put(&w.stores, w.admin_id, defs).await?;
    let (_, token) = w.user_token(&["member", "endpoint.d.call"]).await?;
    let response = w.call_tool(&token, "d", "bad", json!({})).await;
    assert_eq!(response["result"]["isError"], json!(true), "{response:?}");

    // The child's own kind, not `runtime` (its script failure's) nor `nested_failed`, is the
    // parent's cause too (#88).
    let page = events(&w).await;
    let items = page["items"].as_array().context("items")?;
    assert_eq!(items.len(), 2, "{page:#}");
    for event in items {
        assert_eq!(event["code"], json!("output_schema_violation"), "{event:#}");
    }
    let parent = items
        .iter()
        .find(|e| e.get("parent_run_id").is_none_or(Value::is_null))
        .context("the parent run")?;
    assert_eq!(parent["endpoint_slug"], json!("d"), "{parent:#}");
    let run_id = parent["run_id"].as_str().context("run_id")?.parse()?;
    let (detail, _) = w
        .stores
        .run()
        .get(&switchyard::store::RunVisibility::All, run_id)
        .await?
        .context("the parent run")?;
    let errors = detail.errors.context("errors")?;
    let run_level: Vec<&Value> = errors
        .as_array()
        .context("an array")?
        .iter()
        .filter(|e| e.get("index").is_none())
        .collect();
    assert_eq!(run_level.len(), 1, "{errors:#?}");
    assert_eq!(run_level[0]["kind"], json!("output_schema_violation"));
    w.db.teardown().await
}
