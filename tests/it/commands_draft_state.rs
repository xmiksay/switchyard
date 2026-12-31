//! A draft command whose draft is decided while its job runs (issue #84/#85): the job's
//! `$SY_STATE`, applied when it ends, is refused `draft_layer_gone` and nothing lands in the
//! layer. The job waits for a gate file the test creates only after the decision, so the
//! decision always falls between the job's start and the batch.

use crate::command_support;
use crate::common;

use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::json;
use uuid::Uuid;

use common::db_probe::layer_rows;
use common::versions;
use switchyard::authz::Approver;
use switchyard::versioning;

use command_support::{command, test_run, world};

/// Waits until the test run of command `slug` is `running` — dispatched and its job started.
async fn until_running(w: &crate::nested_support::World, slug: &str) -> Result<()> {
    for _ in 0..500 {
        let row =
            w.db.conn
                .query_one(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT count(*) AS n FROM runs WHERE target_slug = $1 AND status = 'running'",
                    [slug.into()],
                ))
                .await?
                .context("a count row")?;
        if row.try_get::<i64>("", "n")? > 0 {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    bail!("the run of {slug} never started")
}

#[tokio::test]
async fn a_draft_decided_while_its_command_runs_gets_none_of_its_state() -> Result<()> {
    let w = world().await?;
    let gate = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("draft-state-gate-{}", Uuid::new_v4()));
    let mut gated = command(
        "gated",
        &[
            "while [ ! -e \"$GATE\" ]; do sleep 0.05; done",
            "echo 'ci/n=1' > \"$SY_STATE\"",
            "echo 1 > \"$SY_RESULT\"",
        ],
        Vec::new(),
    );
    gated
        .env
        .insert("GATE".into(), gate.to_string_lossy().into_owned());
    gated.state.write = BTreeSet::from(["ci/n".to_owned()]);
    // A draft of the admin's own: an approver/admin author test-runs it (R4/O2).
    versions::propose(&w.stores, w.admin_id, vec![versions::command(&gated)]).await?;
    let layer = versioning::change_sets(&w.stores)
        .await?
        .into_iter()
        .flat_map(|s| s.entries)
        .find(|e| e.pending.slug.as_str() == "gated")
        .map(|e| e.pending.id)
        .context("the draft's version")?;

    let decide = async {
        let decided = async {
            until_running(&w, "gated").await?;
            let set = versioning::load_set(&w.stores, layer)
                .await?
                .context("its change set")?;
            versioning::reject(
                &w.stores,
                &Approver::for_tests(w.admin_id),
                layer,
                &set.hash,
            )
            .await
            .map_err(|e| anyhow!("rejecting: {e}"))
        }
        .await;
        // Open the gate however that went: a failure above fails the test, never hangs the run.
        let opened = std::fs::write(&gate, b"go").context("opening the gate");
        decided.and(opened)
    };
    let ((_, body), decided) =
        tokio::join!(test_run(&w, &w.admin_cookie, "gated", json!({})), decide);
    let _ = std::fs::remove_file(&gate);
    decided?;

    assert_eq!(body["draft"], json!(true), "{body:?}");
    assert_eq!(body["status"], json!("failed"), "{body:?}");
    assert_eq!(
        body["exec"]["error_kind"],
        json!("draft_layer_gone"),
        "{body:?}"
    );
    assert_eq!(layer_rows(&w.db.conn, layer).await?, 0, "nothing landed");
    w.db.teardown().await
}
