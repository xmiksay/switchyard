//! Commands over packs and nesting (Fáze 4, Fáze 6): a space import proposes a pack's commands
//! with the endpoints listing them, a personal import brings personal commands that run on the
//! owner's own runner, a pack command without a runner is refused, and a command behind a nested
//! endpoint keeps its own window rather than the parent's `SY_RUN_MAX_DURATION`. Skipped without
//! `TEST_DATABASE_URL`.

mod command_support;
mod common;
mod fixture;
mod nested_support;
mod trigger_support;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use serde_json::json;

use switchyard::model::{Access, EndpointItem, Scope};
use switchyard::pack::{self, ImportChange, PackEndpointItem};

use command_support::{command, test_run, world, world_env};
use common::versions;
use nested_support::{endpoint, slug};

#[tokio::test]
async fn a_space_import_proposes_the_packs_commands() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    let mut pack = pack::export_endpoint(&w.stores, Scope::Space, &slug("cmds")).await?;
    assert!(
        pack.commands.contains_key("echo-tok"),
        "{:?}",
        pack.commands
    );
    let mut hi = pack.commands.get("fail").context("fail exported")?.clone();
    hi.script = vec!["echo hi".into()];
    pack.commands.insert("hi".into(), hi);
    pack.endpoints
        .get_mut("cmds")
        .context("cmds exported")?
        .items
        .push(PackEndpointItem::Command("hi".into()));
    pack::validate(&pack).map_err(|e| anyhow::anyhow!("{e:?}"))?;

    let report = pack::import(&w.stores, &pack, false, Scope::Space, Some(w.admin_id)).await?;
    assert!(report.drafts);
    assert!(
        report
            .commands
            .contains(&("hi".to_owned(), ImportChange::Created)),
        "{:?}",
        report.commands
    );
    assert!(
        report
            .commands
            .contains(&("echo-tok".to_owned(), ImportChange::Unchanged))
    );
    versions::approve_all(&w.stores, w.admin_id).await?;

    let cookie = w.admin_cookie.clone();
    let (status, body) = test_run(&w, &cookie, "hi", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    assert_eq!(body["exec"]["stdout"], json!("$ echo hi\nhi\n"));
    assert_eq!(
        body["value"],
        json!(null),
        "output_schema {{}} and no $SY_RESULT: null"
    );

    // Importing the approved pack again changes nothing.
    let again = pack::import(&w.stores, &pack, true, Scope::Space, Some(w.admin_id)).await?;
    assert!(again.is_idempotent_no_op(), "{again:?}");
    w.db.teardown().await
}

const PERSONAL_PACK: &str = r#"
version: 2
commands:
  mine:
    script: ["echo \"mine:$who\""]
    params: [{name: who, type: string, required: true, pattern: "[a-z]+"}]
    runner: {labels: [laptop]}
    max_duration_ms: 5000
    queue_ttl_ms: 5000
    output_schema: {}
endpoints:
  my-cmds: {write_ceiling: write, items: [{command: mine}]}
"#;

#[tokio::test]
async fn a_personal_import_brings_commands_that_run_on_the_owners_runner() -> Result<()> {
    let Some((w, addr)) = command_support::world_runner(None, &[]).await? else {
        return Ok(());
    };
    let (user, cookie) = w.cookie(&["member"]).await?;
    let (status, body) = w
        .json(
            Method::POST,
            "/api/packs/import?scope=personal",
            None,
            Some(&cookie),
            Some(serde_json::to_value(serde_norway::from_str::<pack::Pack>(
                PERSONAL_PACK,
            )?)?),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let mine = w
        .stores
        .command()
        .get(Scope::User(user), &slug("mine"))
        .await?
        .context("imported")?;
    assert_eq!(mine.runner.labels.len(), 1);

    let _laptop =
        command_support::runner::runner(&w, addr, "laptop", Scope::User(user), &["laptop"], 1)
            .await?;
    let (status, body) = test_run(&w, &cookie, "mine", json!({"who": "me"})).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    assert_eq!(
        body["exec"]["stdout"],
        json!("$ echo \"mine:$who\"\nmine:me\n")
    );
    assert_eq!(body["exec"]["runner"]["name"], json!("laptop"));

    // Without a runner selector a pack command is refused.
    let bad = PERSONAL_PACK.replace("    runner: {labels: [laptop]}\n", "");
    assert!(serde_norway::from_str::<pack::Pack>(&bad).is_err());
    w.db.teardown().await
}

#[tokio::test]
async fn a_nested_command_keeps_its_own_window() -> Result<()> {
    let Some(w) = world_env(4, &[("SY_RUN_MAX_DURATION", "1")]).await? else {
        return Ok(());
    };
    // Outlives SY_RUN_MAX_DURATION, well within its own max_duration.
    let nap = command(
        "nap",
        &["sleep 2", "echo '\"rested\"' > \"$SY_RESULT\""],
        Vec::new(),
    );
    let mut long = endpoint(
        Scope::Space,
        "long",
        vec![EndpointItem::Command(slug("nap"))],
    );
    long.write_ceiling = Access::Write;
    let mut outer = endpoint(
        Scope::Space,
        "outer",
        vec![EndpointItem::Endpoint(slug("long"))],
    );
    outer.write_ceiling = Access::Write;
    versions::put(
        &w.stores,
        w.admin_id,
        vec![
            versions::command(&nap),
            versions::endpoint(&long),
            versions::endpoint(&outer),
        ],
    )
    .await?;

    let (_, token) = w.user_token(&["member", "endpoint.outer.call"]).await?;
    let response = w.call_tool(&token, "outer", "nap", json!({})).await;
    let value = nested_support::tool_value(&response);
    assert_eq!(value, json!("rested"), "{response:?}");
    w.db.teardown().await
}
