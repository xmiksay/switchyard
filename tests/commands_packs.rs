//! Commands over packs and nesting (Fáze 4): a space import proposes a pack's commands with the
//! endpoints listing them, a personal import of a pack with commands is refused
//! `personal_commands_need_runner`, and a command behind a nested endpoint keeps its own window
//! rather than the parent's `SY_RUN_MAX_DURATION`. Skipped without `TEST_DATABASE_URL`.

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
    hi.argv = vec!["/bin/sh".into(), "-c".into(), "echo hi".into()];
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
    assert_eq!(body["value"]["stdout"], json!("hi\n"));

    // Importing the approved pack again changes nothing.
    let again = pack::import(&w.stores, &pack, true, Scope::Space, Some(w.admin_id)).await?;
    assert!(again.is_idempotent_no_op(), "{again:?}");
    w.db.teardown().await
}

#[tokio::test]
async fn a_personal_import_of_a_pack_with_commands_is_refused() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    let pack = pack::export_endpoint(&w.stores, Scope::Space, &slug("cmds")).await?;
    let (status, body) = w
        .json(
            Method::POST,
            "/api/packs/import",
            None,
            Some(&w.admin_cookie),
            Some(serde_json::to_value(&pack)?),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body:?}");
    assert!(
        body.to_string().contains("personal_commands_need_runner"),
        "{body:?}"
    );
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
        &["/bin/sh", "-c", "sleep 2; echo rested"],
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
    assert_eq!(value["stdout"], json!("rested\n"), "{response:?}");
    assert_eq!(value["exit_code"], json!(0), "{response:?}");
    w.db.teardown().await
}
