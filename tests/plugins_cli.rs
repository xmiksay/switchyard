//! Fáze 5: `switchyard plugin list` and `switchyard plugin install` (through `cli::plugin`'s
//! functions, not the binary). A dry run writes nothing; the CLI takes no token.

mod common;
mod fixture;
mod nested_support;
mod plugin_support;

use anyhow::Result;

use switchyard::cli::plugin;

use common::versions;
use nested_support::world;
use plugin_support::{pending, slug};

#[tokio::test]
async fn list_and_install_as_drafts() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    let table = plugin::list(&w.stores).await?;
    assert!(
        table
            .lines()
            .any(|l| l.starts_with("github") && l.contains("not installed"))
    );

    let report = plugin::install(&w.stores, "github", true, &[]).await?;
    assert!(report.dry_run && !report.objects.is_empty());
    assert!(w.stores.plugin().get(&slug("github")).await?.is_none());
    assert!(pending(&w).await?.is_empty());

    // A token is no parameter: the CLI never takes a secret.
    let refused = plugin::install(&w.stores, "github", false, &["token=ghp-like".to_owned()]).await;
    assert!(refused.is_err());

    let report = plugin::install(
        &w.stores,
        "gitlab",
        false,
        &["base_url=https://gitlab.example.com".to_owned()],
    )
    .await?;
    assert!(report.missing.contains("token"));
    assert!(pending(&w).await?.iter().all(|v| v.author.is_none()));
    versions::approve_all(&w.stores, w.admin_id).await?;
    let table = plugin::list(&w.stores).await?;
    let gitlab = table
        .lines()
        .find(|l| l.starts_with("gitlab"))
        .expect("a gitlab row");
    assert!(
        gitlab.contains("installed") && gitlab.ends_with("token"),
        "{gitlab}"
    );
    assert!(plugin::install(&w.stores, "nope", true, &[]).await.is_err());
    Ok(())
}
