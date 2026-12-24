//! `switchyard secrets status|rotate` (identity §8): key rotation for every sealed column.
//!
//! Rotating a key: put the new key first in `SY_SECRET_KEYS` (the old one stays, so existing
//! values still open), restart, run `secrets rotate`, check `secrets status` shows nothing under
//! the old key id, then drop it from `SY_SECRET_KEYS`. Idempotent and safe while the server runs
//! (`store::sealed`). A value that does not open is reported and left untouched, and makes the
//! command exit non-zero.

use anyhow::{Context, Result, bail};

use crate::cli::SecretsAction;
use crate::config::Config;
use crate::store::Stores;

pub async fn run(action: SecretsAction) -> Result<()> {
    let cfg = Config::from_env()?;
    let stores = crate::cli::connect_stores(&cfg).await?;
    match action {
        SecretsAction::Status => status(&stores).await,
        SecretsAction::Rotate { dry_run, batch } => rotate(&stores, dry_run, batch).await,
    }
}

async fn status(stores: &Stores) -> Result<()> {
    let active = stores.secrets().active_kid();
    println!("active key: {active}");
    let counts = stores
        .sealed()
        .status()
        .await
        .context("counting sealed values")?;
    if counts.is_empty() {
        println!("no sealed values");
    }
    for ((column, kid), n) in counts {
        let marker = if kid == active {
            ""
        } else {
            "  (not the active key)"
        };
        println!("{column:<32} {kid:<16} {n}{marker}");
    }
    Ok(())
}

async fn rotate(stores: &Stores, dry_run: bool, batch: u64) -> Result<()> {
    let report = stores
        .sealed()
        .rotate(dry_run, batch)
        .await
        .context("rotating sealed values")?;
    let verb = if dry_run { "would rewrap" } else { "rewrapped" };
    println!(
        "{verb} {}, skipped {} (changed concurrently), unreadable {}",
        report.rewrapped, report.skipped, report.unreadable
    );
    if report.unreadable > 0 {
        bail!(
            "{} sealed value(s) open with no configured key; they were left untouched",
            report.unreadable
        );
    }
    Ok(())
}
