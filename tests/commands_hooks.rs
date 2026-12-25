//! A command is a write (Rozhodnutí 4/O3): a hook delivery whose run started a process is never
//! retried, while one that failed before any write is. Skipped without `TEST_DATABASE_URL`.

mod command_support;
mod common;
mod fixture;
mod nested_support;
mod trigger_support;

use std::collections::BTreeSet;

use anyhow::Result;
use serde_json::json;

use switchyard::model::Scope;
use switchyard::server::triggers::dispatcher::drain;

use nested_support::slug;
use trigger_support::{TWorld, script};

#[tokio::test]
async fn a_delivery_that_ran_a_command_is_never_retried() -> Result<()> {
    let Some(w) = command_support::world().await? else {
        return Ok(());
    };
    let w = TWorld(w);
    // `fail` runs (a finished process is `Ok`), then the script fails on its own.
    let mut after_cmd = script(
        Scope::Space,
        "cmd-then-fail",
        r#"command("fail", #{}).await?; command("echo-tok", #{}).await?; 1"#,
        &[],
        &[],
    );
    after_cmd.commands = BTreeSet::from([slug("fail")]);
    let before = script(
        Scope::Space,
        "fail-first",
        r#"command("echo-tok", #{}).await?; 1"#,
        &[],
        &[],
    );
    common::versions::put(
        &w.stores,
        w.admin_id,
        vec![
            common::versions::script(&after_cmd),
            common::versions::script(&before),
        ],
    )
    .await?;
    let limits = json!({"limits": {"max_attempts": 3}});
    w.space_hook("wrote", "cmd-then-fail", limits.clone()).await;
    w.space_hook("clean", "fail-first", limits).await;
    w.deliver_signed("wrote", "d-1", json!({})).await;
    w.deliver_signed("clean", "d-1", json!({})).await;
    drain(&w.state).await;

    let wrote = &w.deliveries("wrote").await[0];
    assert_eq!((wrote.status.as_str(), wrote.attempts), ("failed", 1));
    let run = w.run(wrote.run_id.expect("a run")).await;
    assert!(run.first_write_at.is_some());

    // Refused before any process: retried.
    let clean = &w.deliveries("clean").await[0];
    assert_eq!((clean.status.as_str(), clean.attempts), ("pending", 1));
    Ok(())
}
