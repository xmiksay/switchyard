//! Uninstalling a plugin (`admin`, one transaction): a tombstone draft for every space object
//! whose current version came from it — a never-approved draft is simply withdrawn — and its
//! hooks deleted at once. Goes by `source_plugin_id`, not by the manifest, so a plugin no longer
//! in the binary still uninstalls. If the space would not validate without its objects (a user's
//! endpoint nests one), nothing happens (`422`). The row stays `uninstalling` until the
//! tombstones are approved; then `PluginStore::sweep` (in the approval) deletes it. A rejected
//! uninstall keeps the objects and the status; a new `apply` makes it `installed` again.

use sea_orm::TransactionTrait;
use uuid::Uuid;

use crate::model::{PluginStatus, Slug};
use crate::store::{Stores, db_err};
use crate::versioning::{self, DraftChange};

use super::apply::load_heads;
use super::report::{Change, ObjectChange, PluginError, UninstallReport, kind_name, owner_of};

pub async fn uninstall(
    stores: &Stores,
    author: Option<Uuid>,
    slug: &Slug,
) -> Result<UninstallReport, PluginError> {
    let txn = stores
        .db()
        .begin()
        .await
        .map_err(db_err("plugin::uninstall"))?;
    let tx = stores.in_txn(&txn);
    tx.version().lock().await?;
    let row = tx
        .plugin()
        .get(slug)
        .await?
        .ok_or_else(|| PluginError::NotInstalled(slug.as_str().to_owned()))?;
    let heads = load_heads(&tx).await?;
    let mut gone = Vec::new();
    for (kind, objects) in &heads {
        for (s, o) in objects {
            if owner_of(o) == Some(Some(row.id)) && o.head().is_some() {
                gone.push((*kind, s.clone()));
            }
        }
    }
    // Dependents first: an instance's tombstone before its service's.
    gone.sort_by(|a, b| b.cmp(a));
    let mut report = UninstallReport {
        plugin: slug.as_str().to_owned(),
        ..Default::default()
    };
    let mut changes = Vec::new();
    for (kind, s) in gone {
        report.objects.push(ObjectChange {
            kind: kind_name(kind),
            slug: s.as_str().to_owned(),
            change: Change::Deleted,
        });
        changes.push(DraftChange::Delete { kind, slug: s });
    }
    if !changes.is_empty() {
        versioning::propose_in(stores, &txn, author, changes).await?;
    }
    for hook in tx.plugin().hooks_of(row.id).await? {
        report.hooks.extend(super::hooks::delete(&tx, &hook).await?);
    }
    tx.plugin()
        .set_status(row.id, PluginStatus::Uninstalling)
        .await?;
    tx.plugin().sweep().await?;
    report.removed = tx.plugin().get(slug).await?.is_none();
    txn.commit().await.map_err(db_err("plugin::uninstall"))?;
    Ok(report)
}
