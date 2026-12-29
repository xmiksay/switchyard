//! Issue #52 — declared access, end to end: an endpoint with a `read` write ceiling refuses a
//! script or command declared `write` (on save), a script declared `read` naming a `write`
//! command is refused on save, and a run of one still cannot run it (refused `not_declared`, no
//! child run) but may run a `read` one, and a trigger still runs a `write` script (its package
//! plan has no ceiling). More rules: `declared_access_rules`; the upgrade: `declared_access_upgrade`.

use crate::command_support;
use crate::common::versions;
use crate::nested_support::{self, slug};
use crate::trigger_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use switchyard::model::{Access, EndpointItem, Scope};
use switchyard::resolve::EndpointPlan;
use switchyard::store::{RunOutcome, RunVisibility};

/// Space script `name`'s package plan (what the CLI and a trigger run).
pub(crate) async fn script_plan(w: &nested_support::World, name: &str) -> Result<EndpointPlan> {
    let item = EndpointItem::Script(slug(name));
    Ok(switchyard::resolve::build_package_plan(&w.stores, Scope::Space, &item).await?)
}

/// Runs space script `name` as a package with `args`.
pub(crate) async fn run_script(
    w: &nested_support::World,
    name: &str,
    args: Value,
) -> Result<switchyard::runtime::RunResult> {
    run_plan(w, script_plan(w, name).await?, name, args).await
}

/// Runs tool `name` of `plan` with `args`, as the CLI.
pub(crate) async fn run_plan(
    w: &nested_support::World,
    plan: EndpointPlan,
    name: &str,
    args: Value,
) -> Result<switchyard::runtime::RunResult> {
    Ok(w.state
        .executor()
        .run(switchyard::runtime::RunSpec {
            plan: std::sync::Arc::new(plan),
            tool: name.into(),
            args,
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
        .await?)
}

/// `POST /api/endpoints` of a space endpoint with the default `read` ceiling listing `item`.
async fn save_read_endpoint(w: &nested_support::World, item: Value) -> (StatusCode, Value) {
    w.json(
        Method::POST,
        "/api/endpoints",
        None,
        Some(&w.admin_cookie),
        Some(json!({"slug": "ro", "scope": "space", "write_ceiling": "read", "items": [item]})),
    )
    .await
}

#[tokio::test]
async fn a_read_endpoint_refuses_write_scripts_and_commands() -> Result<()> {
    let w = command_support::world_with(1).await?;
    let mut uname =
        command_support::command("uname", &["printf '\"up\"' > \"$SY_RESULT\""], vec![]);
    uname.access = Access::Read;
    versions::put(&w.stores, w.admin_id, vec![versions::command(&uname)]).await?;

    for item in [
        json!({"command": "echo-tok"}),
        json!({"script": "uses-cmd"}),
    ] {
        let (status, body) = save_read_endpoint(&w, item.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{item}: {body:?}");
        assert!(
            body.to_string().contains(r#"is declared \"write\""#),
            "{item}: {body:?}"
        );
    }
    let (status, body) = save_read_endpoint(&w, json!({"command": "uname"})).await;
    assert!(status.is_success(), "a read command is fine: {body:?}");

    // The plan view reports each tool's declared access.
    let (status, plan) = w
        .json(
            Method::GET,
            "/api/endpoints/cmds/plan",
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{plan:?}");
    let echo = plan["tools"]
        .as_array()
        .and_then(|t| t.iter().find(|t| t["name"] == "echo-tok"))
        .expect("echo-tok on cmds");
    assert_eq!(echo["access"], json!("write"));
    w.db.teardown().await
}

#[tokio::test]
async fn a_read_script_runs_only_read_commands() -> Result<()> {
    let w = command_support::world_with(1).await?;
    let mut uname =
        command_support::command("uname", &["printf '\"up\"' > \"$SY_RESULT\""], vec![]);
    uname.access = Access::Read;
    let mut reads = trigger_support::script(
        Scope::Space,
        "reads",
        r#"match command(which, #{}).await { Ok(v) => #{ ok: v }, Err(e) => #{ err: e } }"#,
        &[],
        &[],
    );
    reads.access = Access::Read;
    reads.commands = [slug("echo-tok"), slug("uname")].into();
    reads.params = vec![command_support::param("which", true).param];
    // A `read` script naming a `write` command is refused on save (pack rule and plan).
    let err = versions::propose(
        &w.stores,
        w.admin_id,
        vec![versions::command(&uname), versions::script(&reads)],
    )
    .await
    .expect_err("a read script naming a write command");
    assert!(
        err.to_string()
            .contains(r#"scripts.reads: is declared "read" but its commands names "echo-tok""#),
        "{err}"
    );
    reads.commands = [slug("uname")].into();
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::command(&uname), versions::script(&reads)],
    )
    .await?;

    // The runtime refuses it again, should a plan ever hold one (here: put in by hand).
    let mut plan = script_plan(&w, "reads").await?;
    let echo = EndpointItem::Command(slug("echo-tok"));
    let echo_plan = switchyard::resolve::build_package_plan(&w.stores, Scope::Space, &echo).await?;
    plan.command_plans
        .insert(slug("echo-tok"), std::sync::Arc::new(echo_plan));
    plan.script_commands
        .entry(slug("reads"))
        .or_default()
        .insert(slug("echo-tok"));
    let refused = run_plan(&w, plan, "reads", json!({"which": "echo-tok"})).await?;
    let value = refused.value.expect("a value");
    assert_eq!(value["err"]["kind"], json!("not_declared"), "{value:?}");
    assert!(
        value
            .to_string()
            .contains("a script declared read may not call it"),
        "{value:?}"
    );
    let children = w
        .stores
        .run()
        .children(&RunVisibility::All, refused.run_id)
        .await?;
    assert!(children.is_empty(), "nothing was dispatched: {children:?}");

    let allowed = run_script(&w, "reads", json!({"which": "uname"})).await?;
    assert_eq!(allowed.value.expect("a value"), json!({"ok": "up"}));
    w.db.teardown().await
}

#[tokio::test]
async fn a_trigger_still_runs_a_write_script() -> Result<()> {
    let w = trigger_support::world().await?;
    let writes = trigger_support::script(
        Scope::Space,
        "writes",
        r#"api("svc-inst", "put-item", #{}).await?; 1"#,
        &["svc-inst"],
        &[],
    );
    assert_eq!(writes.access, Access::Write);
    versions::put(&w.stores, w.admin_id, vec![versions::script(&writes)]).await?;
    let (status, view) = w
        .json(
            Method::POST,
            "/api/schedules",
            None,
            Some(&w.admin_cookie),
            Some(
                json!({"slug": "nightly", "scope": "space", "script": "writes", "args": {},
                        "cron": "0 3 * * *", "timezone": "UTC", "enabled": true}),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{view:?}");
    let (status, body) = w
        .json(
            Method::POST,
            "/api/schedules/nightly/run",
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    let run_id = body["run_id"].as_str().expect("run_id").parse()?;
    let mut detail = None;
    for _ in 0..200 {
        let (d, _) = w
            .stores
            .run()
            .get(&RunVisibility::All, run_id)
            .await?
            .expect("the run");
        if d.summary.outcome.is_some() {
            detail = Some(d);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let detail = detail.expect("the run ended within 10 s");
    assert_eq!(detail.summary.outcome, Some(RunOutcome::Ok), "{detail:?}");
    assert!(detail.first_write_at.is_some(), "the write went out");
    w.0.db.teardown().await
}
