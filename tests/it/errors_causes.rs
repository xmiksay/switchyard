//! What the Errors section (#67) names as a failed run's cause, and what it leaves out: a run's
//! own failure is a run-level entry of `runs.errors` that wins over a call the script tolerated
//! (`api_try`), and a test session stays a test however it is continued.

use std::collections::BTreeSet;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use switchyard::model::Budgets;

use crate::agent_support::{self, session};
use crate::api_script_errors::seed;
use crate::api_support::{bearer, setup};
use crate::errors_state::get;
use crate::fixture::{Behavior, Fixture};
use crate::nested_support::World;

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

/// Starts `chatty` (a test when `test`), ends it, loses its workspace and continues it: the
/// continuation fails `session_gone`. Its run.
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
    session::wait(w, &id, session::turns(1)).await?;
    session::stop(w, &w.admin_cookie, &id).await;
    session::wait(w, &id, session::ended).await?;
    std::fs::remove_dir_all(session::workspace(&id).context("the session's workspace")?)?;
    let (status, sent) = session::send(w, &w.admin_cookie, &id, "hello?").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{sent:?}");
    let next = sent["run_id"].as_str().context("run_id")?.to_owned();
    let v = session::wait(w, &id, |v| {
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

#[tokio::test]
async fn a_continued_test_session_is_still_a_test() -> Result<()> {
    let w = agent_support::world().await?;
    let run = failed_continuation(&w, true).await?;
    assert_eq!(run["status"], json!("failed"), "{run:#}");
    assert_eq!(run["channel"], json!("test"), "{run:#}");
    let page = events(&w).await;
    assert_eq!(page["total"], json!(0), "{page:#}");
    let (_, count) = w
        .json(
            Method::GET,
            "/api/errors/count",
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(count["events"], json!(0), "{count:#}");

    // The same failure in a session that is no test is an error.
    let run = failed_continuation(&w, false).await?;
    assert_eq!(run["channel"], json!("http"), "{run:#}");
    let page = events(&w).await;
    let listed = page["items"].as_array().into_iter().flatten();
    let listed: Vec<&Value> = listed.filter(|e| e["run_id"] == run["id"]).collect();
    assert_eq!(listed.len(), 1, "{page:#}");
    assert_eq!(listed[0]["code"], json!("session_gone"), "{page:#}");
    w.db.teardown().await
}
