//! `agent()` and `agent_status()` from a script (roadmap Fáze 7): `agent()` returns the run id at
//! once and the script ends while the agent works on, detached (stopping the script never stops
//! it); `agent_status()` reads it; an agent outside the manifest is `not_declared`, a busy agent
//! `agent_busy` before anything is written. Such an agent is a root of its own: cancelled, swept
//! and streamed by its own id, after its script ended. Skipped without `TEST_DATABASE_URL`.

mod agent_support;
mod command_support;
mod common;
mod fixture;
mod nested_support;
mod trigger_support;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use serde_json::{Value, json};

use common::versions;
use nested_support::slug;
use switchyard::model::{EndpointItem, Scope};
use switchyard::store::{RunState, RunVisibility};

async fn run_script(w: &nested_support::World, name: &str, args: Value) -> Result<Value> {
    Ok(run_script_id(w, name, args).await?.1)
}

/// The script's run id and value.
async fn run_script_id(
    w: &nested_support::World,
    name: &str,
    args: Value,
) -> Result<(uuid::Uuid, Value)> {
    run_script_as(w, name, args, None).await
}

/// As the CLI, or as the user `user` (a session caller, plain `member`).
async fn run_script_as(
    w: &nested_support::World,
    name: &str,
    args: Value,
    user: Option<uuid::Uuid>,
) -> Result<(uuid::Uuid, Value)> {
    let item = EndpointItem::Script(slug(name));
    let plan = switchyard::resolve::build_package_plan(&w.stores, Scope::Space, &item).await?;
    let (who, caller) = match user {
        None => (
            switchyard::authz::Principal::cli(),
            switchyard::store::RunCaller {
                kind: switchyard::store::RunCallerKind::Cli,
                id: "cli".into(),
                user_id: None,
                token_id: None,
            },
        ),
        Some(id) => (
            switchyard::authz::Principal::user(
                id,
                Arc::new(switchyard::authz::Perms::parse(&["member".to_owned()])),
                switchyard::authz::EndpointGrants::All,
            ),
            switchyard::store::RunCaller {
                kind: switchyard::store::RunCallerKind::Session,
                id: id.to_string(),
                user_id: Some(id),
                token_id: None,
            },
        ),
    };
    let spec = switchyard::runtime::RunSpec {
        plan: Arc::new(plan),
        tool: name.into(),
        args,
        who,
        caller,
        delegation: switchyard::credential::Delegation::None,
        channel: switchyard::store::RunChannel::Cli,
        parent: None,
        trigger: None,
    };
    let result = w.state.executor().run(spec).await?;
    Ok((result.run_id, result.value.unwrap_or(Value::Null)))
}

async fn wait_done(w: &nested_support::World, id: uuid::Uuid) -> Result<RunState> {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let (d, _) = w
            .stores
            .run()
            .get(&RunVisibility::All, id)
            .await?
            .expect("run");
        if d.summary.status.is_terminal() || Instant::now() > until {
            return Ok(d.summary.status);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn agent_starts_detached_and_agent_status_reads_it() -> Result<()> {
    let Some(w) = agent_support::world().await? else {
        return Ok(());
    };
    let mut starter = trigger_support::script(
        Scope::Space,
        "starter",
        r#"match agent(name, #{ vars: #{ scenario: scenario } }).await { Ok(v) => #{ ok: v }, Err(e) => #{ err: e } }"#,
        &[],
        &[],
    );
    starter.agents = BTreeSet::from([slug("reviewer")]);
    let mut second = command_support::param("scenario", true).param;
    second.position = 1;
    starter.params = vec![command_support::param("name", true).param, second];
    let mut reader = trigger_support::script(
        Scope::Space,
        "reader",
        r#"match agent_status(id).await { Ok(v) => #{ ok: v }, Err(e) => #{ err: e } }"#,
        &[],
        &[],
    );
    reader.agents = BTreeSet::from([slug("reviewer")]);
    reader.params = vec![command_support::param("id", true).param];
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::script(&starter), versions::script(&reader)],
    )
    .await?;

    let started = Instant::now();
    let (script_run, v) = run_script_id(
        &w,
        "starter",
        json!({"name": "reviewer", "scenario": "success"}),
    )
    .await?;
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "agent() must not wait"
    );
    let runs = w.stores.run();
    let first_write = |id| {
        let runs = runs.clone();
        async move {
            let (d, _) = runs.get(&RunVisibility::All, id).await?.expect("run");
            anyhow::Ok(d.first_write_at)
        }
    };
    assert!(
        first_write(script_run).await?.is_some(),
        "a hook is not retried past agent()"
    );
    let id: uuid::Uuid = v["ok"].as_str().unwrap_or_default().parse()?;
    assert_eq!(wait_done(&w, id).await?, RunState::Succeeded);

    let v = run_script(&w, "reader", json!({"id": id.to_string()})).await?;
    assert_eq!(v["ok"]["status"], json!("succeeded"), "{v:?}");
    assert_eq!(
        v["ok"]["result"],
        json!({"verdict": "approve", "findings": []})
    );
    assert_eq!(v["ok"]["cost_usd"], json!(0.0123));
    let v = run_script(
        &w,
        "reader",
        json!({"id": uuid::Uuid::new_v4().to_string()}),
    )
    .await?;
    assert_eq!(v["err"]["kind"], json!("not_found"), "{v:?}");

    let v = run_script(
        &w,
        "starter",
        json!({"name": "other", "scenario": "success"}),
    )
    .await?;
    assert_eq!(v["err"]["kind"], json!("not_declared"), "{v:?}");

    // Busy: refused before anything is written, so a hook delivery would be retried.
    let mut busy = agent_support::reviewer();
    busy.max_concurrent = Some(1);
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::agent("reviewer", &busy)],
    )
    .await?;
    let v = run_script(
        &w,
        "starter",
        json!({"name": "reviewer", "scenario": "timeout"}),
    )
    .await?;
    let slow: uuid::Uuid = v["ok"].as_str().unwrap_or_default().parse()?;
    let (script_run, v) = run_script_id(
        &w,
        "starter",
        json!({"name": "reviewer", "scenario": "success"}),
    )
    .await?;
    assert_eq!(v["err"]["kind"], json!("agent_busy"), "{v:?}");
    assert!(first_write(script_run).await?.is_none());
    wait_done(&w, slow).await?;
    w.db.teardown().await
}

/// A script starts an agent and ends; the agent is its own task root.
async fn started_agent(w: &nested_support::World, user: Option<uuid::Uuid>) -> Result<uuid::Uuid> {
    let (script_run, v) = run_script_as(
        w,
        "starter",
        json!({"name": "reviewer", "scenario": "timeout"}),
        user,
    )
    .await?;
    assert_eq!(wait_done(w, script_run).await?, RunState::Succeeded);
    let id = v["ok"].as_str().unwrap_or_default().parse()?;
    assert_eq!(
        w.stores.run().root_of(id).await?,
        id,
        "an agent run is a root"
    );
    Ok(id)
}

#[tokio::test]
async fn an_agent_outlives_its_script_and_is_cancelled_on_its_own() -> Result<()> {
    let Some(w) = agent_support::world().await? else {
        return Ok(());
    };
    let mut starter = trigger_support::script(
        Scope::Space,
        "starter",
        r#"match agent(name, #{ vars: #{ scenario: scenario } }).await { Ok(v) => #{ ok: v }, Err(e) => #{ err: e } }"#,
        &[],
        &[],
    );
    starter.agents = BTreeSet::from([slug("reviewer")]);
    let mut second = command_support::param("scenario", true).param;
    second.position = 1;
    starter.params = vec![command_support::param("name", true).param, second];
    versions::put(&w.stores, w.admin_id, vec![versions::script(&starter)]).await?;

    // An admin cancels it by its own id after the script ended.
    let id = started_agent(&w, None).await?;
    let (status, body) = w
        .json(
            axum::http::Method::POST,
            &format!("/api/runs/{id}/cancel"),
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, axum::http::StatusCode::ACCEPTED, "{body:?}");
    assert_eq!(wait_done(&w, id).await?, RunState::Cancelled);

    // Disabling its initiator ends it through the supervisor's sweep.
    let (user, _) = w.cookie(&["member"]).await?;
    let id = started_agent(&w, Some(user)).await?;
    w.stores.user().set_disabled(user, true).await?;
    let runs = w.stores.run();
    assert_eq!(
        switchyard::server::runs_supervisor::sweep_once(&runs, &w.state.runs).await,
        1
    );
    assert_eq!(wait_done(&w, id).await?, RunState::Cancelled);
    w.db.teardown().await
}
