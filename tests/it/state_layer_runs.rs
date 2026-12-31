//! A draft run in flight when its draft changes hands (issue #84): the run's state context names
//! the author it started for, and once another editor takes the draft over (emptying its layer)
//! every further state operation of that run — a script's `state_*`, a draft command's
//! `$SY_STATE` batch — is refused `draft_layer_gone` and nothing of it lands in the layer the
//! new author now uses.

use crate::api_support;
use crate::common::db_probe::layer_rows;
use crate::fixture::{Fixture, harness::slug};
use crate::script::support::{plan_with_script, run_with_state, script_def};
use crate::state_layer_author::{draft_run, edit_stash, stash_world};

use anyhow::{Result, anyhow};
use serde_json::json;
use uuid::Uuid;

use api_support::setup;
use switchyard::model::{
    Budgets, DraftLayer, Scope, StateLimits, StatePartition, StateWrite, StateWriteOutcome,
};
use switchyard::script::StateAccess;
use switchyard::store::{BatchWrite, StoreError};

#[tokio::test]
async fn a_run_of_the_previous_author_is_refused_after_a_takeover() -> Result<()> {
    let h = setup().await?;
    stash_world(&h).await?;
    let (a_id, a) = h.cookie_for(&["member", "editor"]).await?;
    let (b_id, b) = h.cookie_for(&["member", "editor"]).await?;
    let layer = edit_stash(&h, &a, r#"state_set("ns", "k", "from-a", #{}).await?; 1"#).await?;
    assert_eq!(draft_run(&h, &a).await?, json!(1));
    assert_eq!(layer_rows(&h.db.conn, layer).await?, 1);

    // A run's state context: the layer and the author it started for.
    let run_of = |author: Uuid| DraftLayer {
        version: layer,
        author: Some(author),
    };
    let part = |author: Uuid| StatePartition {
        scope: Scope::Space,
        layer: Some(run_of(author)),
    };
    let state = h.stores.state();
    assert!(state.get(part(a_id), "ns", "k").await?.is_some(), "A's own");

    // B takes the draft over while A's run is still going.
    edit_stash(&h, &b, "2").await?;
    assert_eq!(layer_rows(&h.db.conn, layer).await?, 0);

    // A's script: every state operation is refused, reads included.
    let f = Fixture::start().await;
    let script_slug = slug("demo-script");
    let mut plan = plan_with_script(&f, &script_slug);
    plan.scope = Scope::Space;
    let access = StateAccess {
        store: state.clone(),
        scope: Scope::Space,
        layer: Some(run_of(a_id)),
        limits: StateLimits::default(),
    };
    let src = r#"
        fn kind(r) { match r { Ok(_) => "ok", Err(e) => e.kind } }
        #{
            set: kind(state_set("ns", "k", "late", #{}).await),
            cas: kind(state_cas("ns", "n", 0, 1, #{}).await),
            hash: kind(state_set("ns", "pin", "1", #{mode: "hash"}).await),
            delete: kind(state_delete("ns", "k").await),
            get: kind(state_get("ns", "k").await),
            compare: kind(state_compare("ns", "pin", "1").await),
        }
    "#;
    let out = run_with_state(
        &plan,
        Budgets::default(),
        &script_slug,
        &script_def(src),
        Some(access),
    )
    .await
    .map_err(|e| anyhow!("{e:?}"))?;
    let gone = "draft_layer_gone";
    assert_eq!(
        out,
        json!({"set": gone, "cas": gone, "hash": gone, "delete": gone, "get": gone,
               "compare": gone})
    );

    // A draft command's `$SY_STATE`, applied when its job ends: refused whole.
    let batch = [BatchWrite {
        namespace: "ns".into(),
        key: "k".into(),
        value: Some(json!("late")),
        expect: None,
    }];
    let applied = state.apply_batch(part(a_id), &batch, 100).await;
    assert!(
        matches!(applied, Err(StoreError::DraftLayerGone)),
        "{applied:?}"
    );
    assert_eq!(
        layer_rows(&h.db.conn, layer).await?,
        0,
        "nothing of A's run landed"
    );

    // B's own runs use the layer as before.
    let set = state
        .set(
            part(b_id),
            "ns",
            "k",
            StateWrite::Value(json!("b")),
            None,
            100,
        )
        .await?;
    assert!(matches!(set, StateWriteOutcome::Written(_)), "{set:?}");
    assert_eq!(layer_rows(&h.db.conn, layer).await?, 1);
    h.db.teardown().await
}
