//! Runners end to end with the real daemon in process (roadmap Fáze 6, "Hotovo"): a command runs
//! on a runner (lease, masked live output, the runner on the run), a dead daemon's run ends
//! `interrupted` and its process is gone, `queue_ttl` → `expired` when no eligible runner is
//! online (wrong labels, wrong scope, someone else's personal runner), revoking a busy runner
//! interrupts its run (its identity survives the runner's deletion), relabelling a connected
//! runner counts at once, and personal runners can be turned off. Skipped without
//! `TEST_DATABASE_URL`.

mod command_support;
mod common;
mod fixture;
mod nested_support;
mod trigger_support;

use std::time::Duration;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

use switchyard::model::{Access, EndpointItem, Scope};
use switchyard::runtime::RunEvent;

use command_support::runner::{self, LEASE_TTL};
use command_support::{TOKEN, all_run_text, command, test_run, wait_run, world_runner};
use common::versions;
use nested_support::{World, endpoint, slug};

async fn start(w: &World, token: &str, ep: &str, tool: &str, args: Value) -> String {
    let (status, body) = w
        .json(
            Method::POST,
            &format!("/api/v1/{ep}/{tool}?wait=0"),
            Some(token),
            None,
            Some(args),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    body["run_id"].as_str().unwrap_or_default().to_owned()
}

async fn runner_of(w: &World, run_id: &str) -> Result<Option<Uuid>> {
    use sea_orm::{ConnectionTrait, Statement};
    let row =
        w.db.conn
            .query_one(Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT runner_id FROM runs WHERE id = $1",
                [run_id.parse::<Uuid>()?.into()],
            ))
            .await?
            .context("run row")?;
    Ok(row.try_get::<Option<Uuid>>("", "runner_id")?)
}

/// Whether any process's command line holds `marker`.
fn process_alive(marker: &str) -> bool {
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read(e.path().join("cmdline")).ok())
        .any(|c| String::from_utf8_lossy(&c).contains(marker))
}

#[tokio::test]
async fn a_command_runs_on_the_runner_with_masked_live_output() -> Result<()> {
    let Some((w, _)) = world_runner(Some(2), &[]).await? else {
        return Ok(());
    };
    let (_, token) = w.user_token(&["member", "endpoint.cmds.call"]).await?;
    let run_id = start(&w, &token, "cmds", "echo-tok", json!({"msg": "via runner"})).await;
    let (mut events, mut rx) = w
        .state
        .runs
        .subscribe(run_id.parse()?)
        .context("the run is live")?;
    let done = wait_run(&w, &token, &run_id, Duration::from_secs(10)).await;
    assert_eq!(done["status"], json!("succeeded"), "{done:?}");
    let (detail, _) = w
        .stores
        .run()
        .get(&switchyard::store::RunVisibility::All, run_id.parse()?)
        .await?
        .context("run")?;
    let exec = detail.exec.context("exec")?;
    assert_eq!(exec["backend"], json!("runner"), "{exec:?}");
    assert_eq!(exec["runner"]["name"], json!("test-runner"));
    assert!(runner_of(&w, &run_id).await?.is_some(), "runs.runner_id");

    // The live output was stored line by line, masked, and streamed before `done`.
    let (status, lines) = w
        .json(
            Method::GET,
            &format!("/api/runs/{run_id}/output"),
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{lines:?}");
    let text = lines.to_string();
    assert!(text.contains("out:***:via runner"), "{text}");
    assert!(text.contains("err:***"), "{text}");
    // The `$ <line>` echo is a stdout line of the live log too.
    let echo = lines.as_array().and_then(|l| {
        l.iter().find(|l| {
            l["line"]
                .as_str()
                .is_some_and(|t| t.starts_with("$ printf 'out:"))
        })
    });
    assert_eq!(echo.map(|l| &l["stream"]), Some(&json!("stdout")), "{text}");
    while let Ok(e) = rx.try_recv() {
        events.push(e);
    }
    let first_output = events
        .iter()
        .position(|e| matches!(e, RunEvent::Output { .. }));
    let done_at = events
        .iter()
        .position(|e| matches!(e, RunEvent::Done { .. }));
    assert!(first_output.is_some(), "{events:?}");
    assert!(
        first_output < done_at || done_at.is_none(),
        "output before done"
    );
    assert!(
        !all_run_text(&w).await?.contains(TOKEN),
        "a secret reached runs.*"
    );
    w.db.teardown().await
}

#[tokio::test]
async fn a_dead_daemon_interrupts_its_run_and_leaves_no_process() -> Result<()> {
    let Some((w, addr)) = world_runner(None, &[]).await? else {
        return Ok(());
    };
    let marker = format!("29.{}", rand_digits());
    let mut nap = command("nap", &[&format!("sleep {marker}")], Vec::new());
    nap.runner.labels = ["dies".to_owned()].into();
    let mut ep = endpoint(
        Scope::Space,
        "naps",
        vec![EndpointItem::Command(slug("nap"))],
    );
    ep.write_ceiling = Access::Write;
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::command(&nap), versions::endpoint(&ep)],
    )
    .await?;
    let daemon = runner::runner(&w, addr, "dies", Scope::Space, &["dies"], 1).await?;
    let (_, token) = w.user_token(&["member", "endpoint.naps.call"]).await?;
    let run_id = start(&w, &token, "naps", "nap", json!({})).await;
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while !process_alive(&marker) && std::time::Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(process_alive(&marker), "the job started");

    daemon.task.abort();
    tokio::time::sleep(LEASE_TTL + Duration::from_millis(300)).await;
    switchyard::server::runners::supervisor::sweep(&w.state, chrono::Utc::now()).await;
    let done = wait_run(&w, &token, &run_id, Duration::from_secs(5)).await;
    assert_eq!(done["status"], json!("interrupted"), "{done:?}");
    assert_eq!(done["outcome"], json!(null));
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(!process_alive(&marker), "the process outlived its daemon");
    w.db.teardown().await
}

fn rand_digits() -> String {
    format!("{:04}", Uuid::new_v4().as_u128() % 10_000)
}

#[tokio::test]
async fn no_eligible_runner_within_queue_ttl_is_expired() -> Result<()> {
    let Some((w, addr)) = world_runner(None, &[]).await? else {
        return Ok(());
    };
    let (alice, alice_cookie) = w.cookie(&["member"]).await?;
    let (bob, _) = w.cookie(&["member"]).await?;
    let mut quick = command("quick", &["true"], Vec::new());
    quick.queue_ttl = Duration::from_secs(1);
    let mut nope = quick.clone();
    nope.slug = slug("nope");
    nope.runner.labels = ["nope".to_owned()].into();
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::command(&quick), versions::command(&nope)],
    )
    .await?;
    let mut mine = quick.clone();
    mine.slug = slug("alices");
    mine.scope = Scope::User(alice);
    w.stores.command().create(&mine).await?;

    // Online: a space runner without the label, and only bob's personal runner.
    let _space = runner::runner(&w, addr, "plain", Scope::Space, &["other"], 2).await?;
    let _bobs = runner::runner(&w, addr, "bobs", Scope::User(bob), &["test"], 2).await?;
    let admin = w.admin_cookie.clone();
    for (cookie, slug) in [
        (&admin, "nope"),
        (&admin, "quick"),
        (&alice_cookie, "alices"),
    ] {
        let (status, body) = test_run(&w, cookie, slug, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{slug}: {body:?}");
        assert_eq!(body["status"], json!("expired"), "{slug}: {body:?}");
        assert_eq!(body["outcome"], json!(null));
        assert_eq!(body["exec"]["error_kind"], json!("expired"));
        let id = body["run_id"].as_str().unwrap_or_default();
        assert_eq!(runner_of(&w, id).await?, None, "{slug}: no runner took it");
    }
    // Alice's own runner takes hers.
    let _alices = runner::runner(&w, addr, "alices", Scope::User(alice), &["test"], 1).await?;
    let (_, body) = test_run(&w, &alice_cookie, "alices", json!({})).await;
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    w.db.teardown().await
}

#[tokio::test]
async fn revoking_a_busy_runner_interrupts_its_run() -> Result<()> {
    let Some((w, _)) = world_runner(Some(1), &[]).await? else {
        return Ok(());
    };
    let (_, token) = w.user_token(&["member", "endpoint.cmds.call"]).await?;
    let run_id = start(&w, &token, "cmds", "sleepy", json!({})).await;
    // Under load the lease may take a while: wait for it rather than for a fixed time.
    let until = std::time::Instant::now() + Duration::from_secs(5);
    let list = loop {
        let (_, list) = w
            .json(
                Method::GET,
                "/api/runners?scope=space",
                None,
                Some(&w.admin_cookie),
                None,
            )
            .await;
        if list[0]["active_leases"] == json!(1) || std::time::Instant::now() > until {
            break list;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let id = list[0]["id"].as_str().unwrap_or_default().to_owned();
    assert_eq!(list[0]["online"], json!(true), "{list:?}");
    assert_eq!(list[0]["active_leases"], json!(1), "{list:?}");
    let (status, _) = w
        .json(
            Method::POST,
            &format!("/api/runners/{id}/revoke"),
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let done = wait_run(&w, &token, &run_id, Duration::from_secs(5)).await;
    assert_eq!(done["status"], json!("interrupted"), "{done:?}");
    // Deleting the runner nulls `runs.runner_id`; its identity stays on the run.
    let (status, _) = w
        .json(
            Method::DELETE,
            &format!("/api/runners/{id}"),
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(runner_of(&w, &run_id).await?, None);
    let exec = exec_of(&w, &run_id).await?;
    assert_eq!(exec["runner"]["id"], json!(id), "{exec:?}");
    assert_eq!(exec["runner"]["name"], json!("test-runner"), "{exec:?}");
    assert!(exec["lease_id"].is_string(), "{exec:?}");
    assert_eq!(exec["error_kind"], json!("runner_revoked"), "{exec:?}");
    w.db.teardown().await
}

async fn exec_of(w: &World, run_id: &str) -> Result<Value> {
    use sea_orm::{ConnectionTrait, Statement};
    let row =
        w.db.conn
            .query_one(Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT exec FROM runs WHERE id = $1",
                [run_id.parse::<Uuid>()?.into()],
            ))
            .await?
            .context("run row")?;
    Ok(row
        .try_get::<Option<Value>>("", "exec")?
        .unwrap_or(Value::Null))
}

#[tokio::test]
async fn relabelling_a_connected_runner_counts_at_once() -> Result<()> {
    let Some((w, addr)) = world_runner(None, &[]).await? else {
        return Ok(());
    };
    let mut on_b = command("on-b", &["true"], Vec::new());
    on_b.queue_ttl = Duration::from_secs(1);
    on_b.runner.labels = ["b".to_owned()].into();
    let mut quick = on_b.clone();
    quick.slug = slug("quick");
    quick.runner.labels = ["test".to_owned()].into();
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::command(&on_b), versions::command(&quick)],
    )
    .await?;
    let daemon = runner::runner(&w, addr, "lab", Scope::Space, &["test", "b"], 2).await?;
    let admin = w.admin_cookie.clone();
    let (_, body) = test_run(&w, &admin, "on-b", json!({})).await;
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");

    let (status, body) = w
        .json(
            Method::PUT,
            &format!("/api/runners/{}", daemon.id),
            None,
            Some(&admin),
            Some(json!({"name": "lab-2", "labels": ["test"]})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body["online"], json!(true), "still connected: {body:?}");
    let (_, body) = test_run(&w, &admin, "on-b", json!({})).await;
    assert_eq!(
        body["status"],
        json!("expired"),
        "label b is gone: {body:?}"
    );
    let (_, body) = test_run(&w, &admin, "quick", json!({})).await;
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    assert_eq!(body["exec"]["runner"]["name"], json!("lab-2"), "{body:?}");
    w.db.teardown().await
}

#[tokio::test]
async fn personal_runners_can_be_turned_off() -> Result<()> {
    let Some((mut w, addr)) = world_runner(None, &[]).await? else {
        return Ok(());
    };
    let mut cfg = runner::fast();
    cfg.personal = false;
    let addr2 = runner::serve(&mut w, cfg).await?;
    let _ = addr;
    let (alice, cookie) = w.cookie(&["member"]).await?;
    let (status, body) = w
        .json(
            Method::POST,
            "/api/runners",
            None,
            Some(&cookie),
            Some(json!({"name": "laptop", "scope": "personal", "labels": ["test"]})),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body:?}");
    assert!(body.to_string().contains("personal_runners_disabled"));
    let (_, token) = runner::register(&w, "laptop", Scope::User(alice), &["test"]).await?;
    assert_eq!(
        command_support::raw::refused_status(addr2, &token).await,
        Some(401)
    );
    let mut mine = command("mine", &["true"], Vec::new());
    mine.scope = Scope::User(alice);
    w.stores.command().create(&mine).await?;
    let (_, body) = test_run(&w, &cookie, "mine", json!({})).await;
    assert_eq!(body["status"], json!("failed"), "{body:?}");
    assert_eq!(body["exec"]["error_kind"], json!("runners_disabled"));
    w.db.teardown().await
}
