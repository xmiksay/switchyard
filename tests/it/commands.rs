//! Commands end to end (roadmap Fáze 4): a test run and an MCP call of an approved command, its
//! masking and the secret nowhere in `runs.*`, argument refusals, `queued → running | expired`,
//! a timeout and a cancel killing the process, the first write marked before the spawn, and
//! `command()` from a script.

use crate::command_support;
use crate::common;
use crate::nested_support;

use std::time::Duration;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use serde_json::json;

use switchyard::store::{RunState, RunVisibility};

use command_support::{
    TOKEN, all_run_text, echo_tok_stdout, echo_tok_value, test_run, world, world_with,
};

#[tokio::test]
async fn a_test_run_masks_the_credential_and_records_no_secret() -> Result<()> {
    let w = world().await?;
    let cookie = w.admin_cookie.clone();
    let (status, body) = test_run(&w, &cookie, "echo-tok", json!({"msg": "hello world"})).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    assert_eq!(body["outcome"], json!("ok"));
    // The value is `$SY_RESULT` (Rozhodnutí 7/Q7); the log — every line echoed like a CI job,
    // never with a value in it — and the exit code live in the run's detail only.
    assert_eq!(body["value"], echo_tok_value("hello world"));
    assert_eq!(
        body["exec"]["stdout"],
        json!(echo_tok_stdout("hello world"))
    );
    assert_eq!(body["exec"]["stderr"], json!("err:***"));
    assert_eq!(body["exec"]["exit_code"], json!(0));
    assert_eq!(body["exec"]["backend"], json!("runner"));
    assert_eq!(body["exec"]["runner"]["name"], json!("test-runner"));
    assert_eq!(body["draft"], json!(false));

    let run_id = body["run_id"].as_str().unwrap().parse()?;
    let (detail, _) = w
        .stores
        .run()
        .get(&RunVisibility::All, run_id)
        .await?
        .unwrap();
    assert_eq!(detail.summary.status, RunState::Succeeded);
    assert!(detail.first_write_at.is_some(), "a command is a write (O3)");
    assert!(detail.exec.is_some());
    assert!(
        !all_run_text(&w).await?.contains(TOKEN),
        "the credential reached a runs column"
    );
    w.db.teardown().await
}

#[tokio::test]
async fn arguments_are_checked_before_anything_runs() -> Result<()> {
    let w = world().await?;
    let cookie = w.admin_cookie.clone();
    for (args, param) in [
        (json!({"msg": "-rf"}), "msg"),
        (json!({"msg": "UPPER"}), "msg"),
        (json!({"msg": "a; rm"}), "msg"),
        (json!({}), "msg"),
    ] {
        let (status, body) = test_run(&w, &cookie, "echo-tok", args).await;
        assert_eq!(status, StatusCode::OK, "{body:?}");
        assert_eq!(body["outcome"], json!("error"), "{body:?}");
        assert_eq!(body["exec"]["error_kind"], json!("invalid_args"));
        assert_eq!(body["exec"]["param"], json!(param));
        assert!(body["exec"].get("exit_code").is_none(), "nothing ran");
    }
    // The preview says the same, and runs nothing: the script untouched, the value a variable,
    // the credential masked.
    let (status, body) = w
        .json(
            Method::POST,
            "/api/commands/echo-tok/preview",
            None,
            Some(&cookie),
            Some(json!({"args": {"msg": "a b"}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], json!(true), "{body:?}");
    assert_eq!(body["argv"][0], json!("/bin/sh"));
    assert!(!body["argv"][3].as_str().unwrap_or_default().contains("a b"));
    assert_eq!(body["env"]["msg"], json!("a b"));
    assert_eq!(body["env"]["TOKEN"], json!("***"));
    assert_eq!(body["env"]["GREETING"], json!("hello"));
    assert_eq!(body["runner"]["labels"], json!(["test"]));
    w.db.teardown().await
}

#[tokio::test]
async fn a_failing_process_is_an_error_with_its_output() -> Result<()> {
    let w = world().await?;
    let cookie = w.admin_cookie.clone();
    let (_, body) = test_run(&w, &cookie, "fail", json!({})).await;
    assert_eq!(body["status"], json!("failed"), "{body:?}");
    assert_eq!(body["outcome"], json!("error"));
    assert_eq!(body["value"], json!(null));
    assert_eq!(body["exec"]["exit_code"], json!(3));
    assert_eq!(body["exec"]["stdout"], json!("$ echo bad\nbad\n$ exit 3\n"));
    assert_eq!(body["exec"]["error_kind"], json!("exit"));
    w.db.teardown().await
}

#[tokio::test]
async fn a_command_past_its_max_duration_times_out() -> Result<()> {
    let w = world().await?;
    let cookie = w.admin_cookie.clone();
    // `sleepy` sleeps 30 s under a 3 s `max_duration`: killed at its deadline, not when the
    // sleep ends. The process's own duration (measured by the runner) is the bound; the wall
    // clock also holds queueing and the shim's start, which a loaded CI machine stretches.
    let started = std::time::Instant::now();
    let (_, body) = test_run(&w, &cookie, "sleepy", json!({})).await;
    assert!(started.elapsed() < Duration::from_secs(30), "{body:?}");
    assert_eq!(body["status"], json!("timed_out"), "{body:?}");
    assert_eq!(body["outcome"], json!("timeout"));
    assert_eq!(body["exec"]["killed_by"], json!("timeout"));
    let ran = body["exec"]["duration_ms"]
        .as_u64()
        .context("duration_ms")?;
    assert!((3000..15_000).contains(&ran), "ran {ran} ms: {body:?}");
    w.db.teardown().await
}

#[tokio::test]
async fn an_mcp_call_runs_the_command_and_a_cancel_kills_it() -> Result<()> {
    let w = world().await?;
    let (_, token) = w.user_token(&["member", "endpoint.cmds.call"]).await?;
    let tools = w.tools(&token, "cmds").await.expect("tools");
    assert!(
        tools.contains("echo-tok") && tools.contains("sleepy"),
        "{tools:?}"
    );
    let response = w
        .call_tool(&token, "cmds", "echo-tok", json!({"msg": "via mcp"}))
        .await;
    let value = nested_support::tool_value(&response);
    assert_eq!(value, echo_tok_value("via mcp"), "{response:?}");
    assert_eq!(
        response["result"]["structuredContent"],
        echo_tok_value("via mcp"),
        "{response:?}"
    );
    let listed = w.rpc(&token, "cmds", "tools/list", json!({})).await;
    let echo = listed["result"]["tools"]
        .as_array()
        .and_then(|t| t.iter().find(|t| t["name"] == "echo-tok"))
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        echo["outputSchema"]["required"],
        json!(["msg"]),
        "{listed:?}"
    );

    // `sleepy` is cut short by a cancel long before its own max_duration would.
    let (status, body) = w
        .json(
            Method::POST,
            "/api/v1/cmds/sleepy?wait=0",
            Some(&token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    let run_id = body["run_id"].as_str().unwrap().to_owned();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (status, _) = w
        .json(
            Method::POST,
            &format!("/api/v1/runs/{run_id}/cancel"),
            Some(&token),
            None,
            None,
        )
        .await;
    assert!(status.is_success());
    let done = command_support::wait_run(&w, &token, &run_id, Duration::from_secs(5)).await;
    assert_eq!(done["status"], json!("cancelled"), "{done:?}");
    assert!(!all_run_text(&w).await?.contains(TOKEN));
    w.db.teardown().await
}

#[tokio::test]
async fn the_concurrency_cap_queues_and_then_expires() -> Result<()> {
    let w = world_with(1).await?;
    let (_, token) = w.user_token(&["member", "endpoint.cmds.call"]).await?;
    let (status, body) = w
        .json(
            Method::POST,
            "/api/v1/cmds/sleepy?wait=0",
            Some(&token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    // While `sleepy` holds the only slot, a second command waits `queued`…
    let (_, queued) = w
        .json(
            Method::POST,
            "/api/v1/cmds/fail?wait=0",
            Some(&token),
            None,
            None,
        )
        .await;
    let queued_id = queued["run_id"].as_str().unwrap().to_owned();
    let (_, detail) = w
        .json(
            Method::GET,
            &format!("/api/v1/runs/{queued_id}"),
            Some(&token),
            None,
            None,
        )
        .await;
    assert_eq!(detail["status"], json!("queued"), "{detail:?}");
    // …and runs once the slot frees.
    let done = command_support::wait_run(&w, &token, &queued_id, Duration::from_secs(10)).await;
    assert_eq!(done["status"], json!("failed"), "{done:?}");

    // A queue_ttl shorter than the wait: `expired`, nothing spawned.
    let mut short = command_support::command("short", &["/bin/true"], Vec::new());
    short.queue_ttl = Duration::from_secs(1);
    let mut ep = nested_support::endpoint(
        switchyard::model::Scope::Space,
        "cmds2",
        vec![
            switchyard::model::EndpointItem::Command(nested_support::slug("short")),
            switchyard::model::EndpointItem::Command(nested_support::slug("sleepy")),
        ],
    );
    ep.write_ceiling = switchyard::model::Access::Write;
    common::versions::put(
        &w.stores,
        w.admin_id,
        vec![
            common::versions::command(&short),
            common::versions::endpoint(&ep),
        ],
    )
    .await?;
    let (_, token2) = w.user_token(&["member", "endpoint.cmds2.call"]).await?;
    w.json(
        Method::POST,
        "/api/v1/cmds2/sleepy?wait=0",
        Some(&token2),
        None,
        None,
    )
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (_, expired) = w
        .json(
            Method::POST,
            "/api/v1/cmds2/short?wait=5",
            Some(&token2),
            None,
            None,
        )
        .await;
    assert_eq!(expired["status"], json!("expired"), "{expired:?}");
    assert_eq!(expired["outcome"], json!(null));
    w.db.teardown().await
}

#[tokio::test]
async fn a_script_runs_a_command_as_a_child_run() -> Result<()> {
    let w = world().await?;
    let item = switchyard::model::EndpointItem::Script(nested_support::slug("uses-cmd"));
    let plan =
        switchyard::resolve::build_package_plan(&w.stores, switchyard::model::Scope::Space, &item)
            .await?;
    let result = w
        .state
        .executor()
        .run(switchyard::runtime::RunSpec {
            plan: std::sync::Arc::new(plan),
            tool: "uses-cmd".into(),
            args: json!({"msg": "from rune"}),
            who: switchyard::authz::Principal::cli(),
            caller: switchyard::store::RunCaller {
                kind: switchyard::store::RunCallerKind::Cli,
                id: "cli".into(),
                user_id: None,
                token_id: None,
            },
            delegation: switchyard::credential::Delegation::None,
            channel: switchyard::store::RunChannel::Cli,
            parent: None,
            trigger: None,
        })
        .await?;
    let value = result.value.expect("a value");
    // `command()` returns exactly the value every other caller gets.
    assert_eq!(value["ok"], echo_tok_value("from rune"), "{value:?}");
    let children = w
        .stores
        .run()
        .children(&RunVisibility::All, result.run_id)
        .await?;
    let child = children[0].id;
    let (detail, _) = w
        .stores
        .run()
        .get(&RunVisibility::All, child)
        .await?
        .unwrap();
    assert_eq!(detail.summary.parent_run_id, Some(result.run_id));
    assert_eq!(
        detail.summary.target_kind,
        switchyard::store::RunTargetKind::Command
    );
    // The parent is marked as having written too: a hook would not retry it.
    let (parent, _) = w
        .stores
        .run()
        .get(&RunVisibility::All, result.run_id)
        .await?
        .unwrap();
    assert!(parent.first_write_at.is_some());
    assert!(!all_run_text(&w).await?.contains(TOKEN));
    w.db.teardown().await
}
