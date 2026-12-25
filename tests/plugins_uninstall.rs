//! Fáze 5 "Hotovo": uninstalling tombstones the plugin's objects (by provenance) and deletes its
//! hooks at once; the approval removes the live rows and the plugin row. A never-approved install
//! goes at once; a user's object depending on the plugin blocks it (`422`, nothing changes); a
//! rejected uninstall stays `uninstalling` until the next apply, and so does a pending one — which
//! keeps the token's credential and the instance's binding.

mod common;
mod fixture;
mod nested_support;
mod plugin_support;

use anyhow::{Context, Result};

use switchyard::authz::Approver;
use switchyard::model::{EndpointItem, PluginStatus, Scope};
use switchyard::plugin::{self, Change, PluginError};
use switchyard::versioning;

use common::versions;
use nested_support::world;
use plugin_support::{TOKEN, V1, apply, live_plugin, pending, slug};

async fn uninstall(w: &nested_support::World) -> Result<plugin::UninstallReport, PluginError> {
    plugin::uninstall(&w.stores, Some(w.admin_id), &slug("example")).await
}

#[tokio::test]
async fn uninstall_tombstones_and_the_approval_removes_everything() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    apply(&w, V1, None, false).await?;
    versions::approve_all(&w.stores, w.admin_id).await?;
    let report = uninstall(&w).await?;
    assert!(!report.removed);
    assert!(report.objects.iter().all(|o| o.change == Change::Deleted));
    assert_eq!(report.objects.len(), 5, "{report:?}");
    assert_eq!(report.hooks.len(), 1);
    // Hooks go at once; the objects stay live until the approval.
    assert!(
        w.stores
            .hook()
            .get(&slug("example-events"))
            .await?
            .is_none()
    );
    assert!(live_plugin(&w, "services", "example").await?.is_some());
    let row = w
        .stores
        .plugin()
        .get(&slug("example"))
        .await?
        .context("row")?;
    assert_eq!(row.status, PluginStatus::Uninstalling);
    assert!(pending(&w).await?.iter().all(|v| v.deleted));

    versions::approve_all(&w.stores, w.admin_id).await?;
    for (table, s) in [
        ("services", "example"),
        ("api_calls", "example-get-item"),
        ("instances", "example"),
        ("scripts", "example-normalize"),
        ("endpoints", "example"),
    ] {
        assert_eq!(live_plugin(&w, table, s).await?, None, "{table}");
    }
    assert!(w.stores.plugin().get(&slug("example")).await?.is_none());
    Ok(())
}

#[tokio::test]
async fn a_never_approved_install_uninstalls_at_once() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    apply(&w, V1, None, false).await?;
    let report = uninstall(&w).await?;
    assert!(report.removed, "{report:?}");
    assert!(pending(&w).await?.is_empty());
    assert!(w.stores.plugin().get(&slug("example")).await?.is_none());
    assert!(matches!(
        uninstall(&w).await,
        Err(PluginError::NotInstalled(_))
    ));
    Ok(())
}

#[tokio::test]
async fn a_user_endpoint_nesting_the_plugin_blocks_the_uninstall() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    apply(&w, V1, None, false).await?;
    versions::approve_all(&w.stores, w.admin_id).await?;
    let mine = nested_support::endpoint(
        Scope::Space,
        "mine",
        vec![EndpointItem::Endpoint(slug("example"))],
    );
    versions::put(&w.stores, w.admin_id, vec![versions::endpoint(&mine)]).await?;
    let Err(PluginError::Invalid(errors)) = uninstall(&w).await else {
        panic!("the nesting endpoint must block it");
    };
    assert!(!errors.is_empty());
    let row = w
        .stores
        .plugin()
        .get(&slug("example"))
        .await?
        .context("row")?;
    assert_eq!(row.status, PluginStatus::Installed);
    assert!(
        w.stores
            .hook()
            .get(&slug("example-events"))
            .await?
            .is_some()
    );
    assert!(pending(&w).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_rejected_uninstall_stays_until_the_next_apply() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    apply(&w, V1, None, false).await?;
    versions::approve_all(&w.stores, w.admin_id).await?;
    uninstall(&w).await?;
    for set in versioning::change_sets(&w.stores).await? {
        let any = set.entries.first().context("an entry")?.pending.id;
        versioning::reject(&w.stores, &Approver::for_tests(w.admin_id), any, &set.hash)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
    }
    assert!(live_plugin(&w, "services", "example").await?.is_some());
    let row = w
        .stores
        .plugin()
        .get(&slug("example"))
        .await?
        .context("row")?;
    assert_eq!(row.status, PluginStatus::Uninstalling);

    let report = apply(&w, V1, None, false).await?;
    // The objects are as the manifest has them; only the hook comes back.
    assert_eq!(
        report.hooks.first().map(|h| h.change),
        Some(Change::Created)
    );
    let row = w
        .stores
        .plugin()
        .get(&slug("example"))
        .await?
        .context("row")?;
    assert_eq!(row.status, PluginStatus::Installed);
    Ok(())
}

#[tokio::test]
async fn an_apply_over_a_pending_uninstall_keeps_the_token_and_the_binding() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    apply(&w, V1, Some(TOKEN), false).await?;
    versions::approve_all(&w.stores, w.admin_id).await?;
    uninstall(&w).await?;
    assert!(pending(&w).await?.iter().all(|v| v.deleted));

    let report = apply(&w, V1, None, false).await?;
    assert!(
        report.missing.is_empty(),
        "the live token counts: {report:?}"
    );
    assert!(
        pending(&w).await?.iter().all(|v| !v.deleted),
        "every tombstone is replaced"
    );
    versions::approve_all(&w.stores, w.admin_id).await?;

    let auth = w
        .stores
        .authorization()
        .get(Scope::Space, &slug("example-token"))
        .await?
        .context("the authorization stays")?;
    assert!(auth.credential.is_some());
    let inst = w
        .stores
        .instance()
        .get(Scope::Space, &slug("example"))
        .await?
        .context("the instance stays")?;
    assert_eq!(inst.authorization, Some(slug("example-token")));
    let row = w
        .stores
        .plugin()
        .get(&slug("example"))
        .await?
        .context("row")?;
    assert_eq!(row.status, PluginStatus::Installed);
    Ok(())
}
