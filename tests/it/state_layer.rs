//! The draft state layer (roadmap 2c, O1; design §5): a draft run reads through to the space's
//! state, writes and deletes only in its pending version's layer (kept across runs), production
//! never sees the layer, and the layer dies with the version's decision.

use crate::common;

use anyhow::{Result, anyhow};
use serde_json::json;

use common::ScratchDb;
use common::versions as v;
use switchyard::authz::Approver;
use switchyard::model::{
    Budgets, DraftLayer, Scope, ScriptDef, StatePartition, StateWrite, StateWriteOutcome,
};
use switchyard::store::{StateStore, StoreError, Stores};
use switchyard::versioning;

const KEYS: u64 = 2;

fn value(n: i64) -> StateWrite {
    StateWrite::Value(json!(n))
}

/// A space script `slug` running `source`.
pub(crate) fn space_script(slug: &str, source: &str) -> Result<ScriptDef> {
    Ok(ScriptDef {
        access: switchyard::model::Access::Write,
        output_schema: serde_json::json!({}),
        scope: Scope::Space,
        slug: slug.parse()?,
        source: source.into(),
        params: vec![],
        instances: Default::default(),
        budgets: Budgets::default(),
        description: None,
        endpoints: Default::default(),
        commands: Default::default(),
        agents: Default::default(),
    })
}

/// A pending space script's version id — a real layer key (`state_entries.layer` references it).
pub(crate) async fn pending_layer(
    stores: &Stores,
    user: uuid::Uuid,
    slug: &str,
) -> Result<uuid::Uuid> {
    let script = space_script(slug, "1")?;
    v::propose(stores, user, vec![v::script(&script)]).await?;
    let set = versioning::change_sets(stores)
        .await?
        .into_iter()
        .find(|s| s.entries.iter().any(|e| e.pending.slug.as_str() == slug))
        .ok_or_else(|| anyhow!("no set"))?;
    Ok(set.entries[0].pending.id)
}

#[tokio::test]
async fn a_draft_layer_reads_through_and_keeps_its_writes() -> Result<()> {
    let db = ScratchDb::create().await?;
    db.migrate_up().await?;
    let user = db.create_user().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let state = StateStore::new(db.conn.clone());
    let layer = pending_layer(&stores, user, "drafty").await?;
    let draft = StatePartition {
        scope: Scope::Space,
        layer: Some(DraftLayer {
            version: layer,
            author: Some(user),
        }),
    };

    state
        .set(Scope::Space, "ns", "live", value(1), None, KEYS)
        .await?;
    state
        .set(Scope::Space, "ns", "gone", value(2), None, KEYS)
        .await?;

    // Reads fall through to production.
    let live = state.get(draft, "ns", "live").await?.expect("read through");
    assert_eq!(live.value, Some(json!(1)));

    // A write stays in the layer: production never sees it.
    let written = state
        .set(draft, "ns", "live", value(10), None, KEYS)
        .await?;
    let StateWriteOutcome::Written(layer_version) = written else {
        panic!("{written:?}");
    };
    assert_eq!(
        state.get(draft, "ns", "live").await?.and_then(|e| e.value),
        Some(json!(10))
    );
    assert_eq!(
        state
            .get(Scope::Space, "ns", "live")
            .await?
            .and_then(|e| e.value),
        Some(json!(1))
    );

    // A delete in the layer hides the production key there only.
    assert!(state.delete(draft, "ns", "gone").await?);
    assert_eq!(state.get(draft, "ns", "gone").await?, None);
    assert!(state.get(Scope::Space, "ns", "gone").await?.is_some());

    // cas compares the effective version.
    assert_eq!(
        state
            .cas(draft, "ns", "live", 1, value(11), None, KEYS)
            .await?,
        StateWriteOutcome::VersionMismatch
    );
    assert!(matches!(
        state
            .cas(draft, "ns", "live", layer_version, value(11), None, KEYS)
            .await?,
        StateWriteOutcome::Written(_)
    ));
    assert!(matches!(
        state
            .cas(draft, "ns", "gone", 0, value(3), None, KEYS)
            .await?,
        StateWriteOutcome::Written(_)
    ));

    // The key limit counts the layer's own keys (production holds two already).
    assert_eq!(
        state
            .set(draft, "ns", "third", value(4), None, KEYS)
            .await?,
        StateWriteOutcome::KeyLimit
    );

    // A decision ends the layer.
    let set = versioning::load_set(&stores, layer)
        .await?
        .expect("open set");
    versioning::reject(&stores, &Approver::for_tests(user), layer, &set.hash)
        .await
        .map_err(|e| anyhow!("{e}"))?;
    assert_eq!(
        state
            .get(Scope::Space, "ns", "live")
            .await?
            .and_then(|e| e.value),
        Some(json!(1))
    );
    assert!(state.get(Scope::Space, "ns", "gone").await?.is_some());
    // A run still holding the layer is refused, reading or writing (issue #84).
    let read = state.get(draft, "ns", "live").await;
    assert!(matches!(read, Err(StoreError::DraftLayerGone)), "{read:?}");
    let write = state.set(draft, "ns", "late", value(3), None, KEYS).await;
    assert!(
        matches!(write, Err(StoreError::DraftLayerGone)),
        "{write:?}"
    );
    db.teardown().await
}
