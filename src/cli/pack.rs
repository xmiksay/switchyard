//! `switchyard export --endpoint <slug>` writes YAML to stdout; `switchyard import <path>
//! [--dry-run]` validates and imports it. Validation always runs first and reports every
//! failure it finds — see [`crate::pack::validate`] — so a hand-written pack doesn't need
//! repeated fix-and-retry cycles to surface every problem.

use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::config::Config;
use crate::model::{Scope, Slug};
use crate::pack::ImportChange;

pub async fn export(endpoint: &str) -> Result<()> {
    let slug: Slug = endpoint
        .parse()
        .with_context(|| format!("{endpoint:?} is not a valid slug"))?;
    let cfg = Config::from_env()?;
    let stores = crate::cli::connect_stores(&cfg).await?;
    let scope = stores
        .endpoint()
        .scope_of(&slug)
        .await?
        .with_context(|| format!("endpoint {endpoint:?} does not exist"))?;

    let pack = crate::pack::export_endpoint(&stores, scope, &slug)
        .await
        .with_context(|| format!("exporting endpoint {endpoint:?}"))?;
    let yaml = serde_norway::to_string(&pack).context("serializing pack as YAML")?;
    print!("{yaml}");
    Ok(())
}

/// `user` is `None` for `--space` (clap requires exactly one of the two).
pub async fn import(path: &Path, dry_run: bool, user: Option<&str>) -> Result<()> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let parsed: crate::pack::Pack = serde_norway::from_str(&text)
        .with_context(|| format!("parsing {} as a pack", path.display()))?;

    if let Err(errors) = crate::pack::validate(&parsed) {
        eprintln!(
            "{} failed validation ({} problem(s)):",
            path.display(),
            errors.len()
        );
        for e in &errors {
            eprintln!("  - {e}");
        }
        bail!("validation failed, nothing imported");
    }

    let cfg = Config::from_env()?;
    let stores = crate::cli::connect_stores(&cfg).await?;
    let scope = match user {
        Some(user) => Scope::User(crate::cli::resolve_user(&stores, user).await?.id),
        None => Scope::Space,
    };

    let report = crate::pack::import(&stores, &parsed, dry_run, scope, None)
        .await
        .with_context(|| format!("importing {}", path.display()))?;

    if dry_run {
        println!("dry run — nothing written");
    } else if report.drafts {
        println!(
            "proposed as drafts — an approver approves them in the UI (Changes); the CLI never \
             approves"
        );
    }
    print_rows("services", &report.services);
    print_rows("api_calls", &report.api_calls);
    print_rows("instances", &report.instances);
    print_rows("scripts", &report.scripts);
    print_rows("commands", &report.commands);
    print_rows("endpoints", &report.endpoints);
    Ok(())
}

fn print_rows(label: &str, rows: &[(String, ImportChange)]) {
    if rows.is_empty() {
        return;
    }
    println!("{label}:");
    for (slug, change) in rows {
        let verb = match change {
            ImportChange::Created => "create",
            ImportChange::Updated => "update",
            ImportChange::Unchanged => "unchanged",
        };
        println!("  {verb:<9} {slug}");
    }
}
