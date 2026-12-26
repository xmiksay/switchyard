//! Plans over a change set that is not approved: the set is materialized into a transaction,
//! the plans are built there, and the transaction is rolled back (R2c/T1). What the approval screen
//! shows as "tools after" and what a draft run executes.

use std::collections::BTreeMap;

use sea_orm::TransactionTrait;

use crate::model::{Scope, Slug, VersionRecord};
use crate::resolve::{EndpointPlan, build_plan};
use crate::store::{StoreError, Stores};

/// Each of `endpoints` planned as if `versions` were approved. `Err` (outer): the set does not
/// even materialize; `Err` (per endpoint): that endpoint does not plan.
pub async fn draft_plans(
    stores: &Stores,
    versions: &[VersionRecord],
    endpoints: &[Slug],
) -> Result<Result<BTreeMap<Slug, Result<EndpointPlan, String>>, String>, StoreError> {
    let txn = stores
        .db()
        .begin()
        .await
        .map_err(crate::store::db_err("versioning::draft_plans"))?;
    let tx = stores.in_txn(&txn);
    let refs: Vec<&VersionRecord> = versions.iter().collect();
    if let Err(e) = super::materialize(&tx, &refs).await {
        return Ok(Err(e.to_string()));
    }
    let mut out = BTreeMap::new();
    for slug in endpoints {
        let plan = build_plan(&tx, Scope::Space, slug)
            .await
            .map_err(|e| e.to_string());
        out.insert(slug.clone(), plan);
    }
    drop(tx);
    // Dropping an open transaction rolls it back: nothing of the draft is ever committed.
    txn.rollback()
        .await
        .map_err(crate::store::db_err("versioning::draft_plans"))?;
    Ok(Ok(out))
}

/// A script's or command's package plan (roadmap Fáze 3: what a hook runs; Fáze 4: a command's
/// test run) as if `versions` were approved — a replayed delivery or a test run against the
/// draft. `Err` (outer, inner) as for [`draft_plans`].
pub async fn draft_package(
    stores: &Stores,
    versions: &[VersionRecord],
    item: &crate::model::EndpointItem,
) -> Result<Result<Result<EndpointPlan, String>, String>, StoreError> {
    let txn = stores
        .db()
        .begin()
        .await
        .map_err(crate::store::db_err("versioning::draft_package"))?;
    let tx = stores.in_txn(&txn);
    let refs: Vec<&VersionRecord> = versions.iter().collect();
    if let Err(e) = super::materialize(&tx, &refs).await {
        return Ok(Err(e.to_string()));
    }
    let plan = crate::resolve::build_package_plan(&tx, Scope::Space, item)
        .await
        .map_err(|e| e.to_string());
    drop(tx);
    txn.rollback()
        .await
        .map_err(crate::store::db_err("versioning::draft_package"))?;
    Ok(Ok(plan))
}

/// [`draft_package`] for an agent (Fáze 7): its pending version planned over its change set in a
/// rolled-back transaction.
pub async fn draft_agent_package(
    stores: &Stores,
    versions: &[VersionRecord],
    slug: &crate::model::Slug,
) -> Result<Result<Result<EndpointPlan, String>, String>, StoreError> {
    let txn = stores
        .db()
        .begin()
        .await
        .map_err(crate::store::db_err("versioning::draft_agent_package"))?;
    let tx = stores.in_txn(&txn);
    let refs: Vec<&VersionRecord> = versions.iter().collect();
    if let Err(e) = super::materialize(&tx, &refs).await {
        return Ok(Err(e.to_string()));
    }
    let plan = crate::resolve::agent::agent_package(&tx, Scope::Space, slug)
        .await
        .map_err(|e| e.to_string());
    drop(tx);
    txn.rollback()
        .await
        .map_err(crate::store::db_err("versioning::draft_agent_package"))?;
    Ok(Ok(plan))
}
