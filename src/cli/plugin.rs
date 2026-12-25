//! `switchyard plugin list` and `switchyard plugin install <name> [--dry-run] [--param k=v]`
//! (roadmap Fáze 5). Installing from the CLI proposes drafts like `import --space` (author
//! `None`) and never takes a secret: a `token` config is filled in the UI by an `admin` (I4).
//! Uninstalling is the UI's and the API's only.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use anyhow::{Context, Result, bail};

use crate::config::Config;
use crate::plugin::{self, ApplyInput, ApplyReport, PluginError, catalog};
use crate::store::Stores;

use super::PluginAction;

pub async fn run(action: PluginAction) -> Result<()> {
    let cfg = Config::from_env()?;
    let stores = super::connect_stores(&cfg).await?;
    match action {
        PluginAction::List => print!("{}", list(&stores).await?),
        PluginAction::Install {
            name,
            dry_run,
            params,
        } => {
            let report = install(&stores, &name, dry_run, &params).await?;
            print!("{}", render(&report));
        }
    }
    Ok(())
}

/// The catalog joined with what is installed, as a table.
pub async fn list(stores: &Stores) -> Result<String> {
    let rows: BTreeMap<String, _> = stores
        .plugin()
        .list()
        .await?
        .into_iter()
        .map(|r| (r.slug.as_str().to_owned(), r))
        .collect();
    let mut names: Vec<&String> = catalog::shared()
        .entries
        .keys()
        .chain(rows.keys())
        .collect();
    names.sort();
    names.dedup();
    let mut out = format!(
        "{:<12} {:<10} {:<10} {:<13} {:>7}  {}\n",
        "NAME", "AVAILABLE", "INSTALLED", "STATUS", "PENDING", "MISSING"
    );
    for name in names {
        let entry = catalog::shared().get(name);
        let row = rows.get(name);
        let (pending, missing) = match (row, entry) {
            (Some(r), Some(e)) => (
                plugin::objects(stores, r.id)
                    .await?
                    .iter()
                    .filter(|o| o.state != plugin::ObjectState::Live)
                    .count(),
                plugin::missing_config(stores, &e.manifest).await?,
            ),
            _ => (0, Default::default()),
        };
        let missing: Vec<&str> = missing.iter().map(String::as_str).collect();
        let _ = writeln!(
            out,
            "{:<12} {:<10} {:<10} {:<13} {:>7}  {}",
            name,
            entry.map_or("-", |e| e.manifest.version.as_str()),
            row.map_or("-", |r| r.version.as_str()),
            row.map_or(
                if entry.is_some() {
                    "not installed"
                } else {
                    "-"
                },
                |r| r.status.as_str()
            ),
            pending,
            missing.join(",")
        );
    }
    Ok(out)
}

/// Installs or updates built-in plugin `name` as drafts. `params` are `key=value` (`base_url`).
pub async fn install(
    stores: &Stores,
    name: &str,
    dry_run: bool,
    params: &[String],
) -> Result<ApplyReport> {
    let entry = catalog::shared()
        .get(name)
        .with_context(|| format!("no built-in plugin {name:?} (see `switchyard plugin list`)"))?;
    let mut input = ApplyInput::default();
    for p in params {
        let Some((k, v)) = p.split_once('=') else {
            bail!("--param must be KEY=VALUE, got {p:?}");
        };
        input.params.insert(k.to_owned(), v.to_owned());
    }
    match plugin::apply(stores, None, &entry.manifest, &entry.yaml, input, dry_run).await {
        Ok(report) => Ok(report),
        Err(PluginError::Conflicts(conflicts)) => {
            let names: Vec<String> = conflicts
                .iter()
                .map(|c| format!("{} {:?} ({})", c.kind, c.slug, c.owner))
                .collect();
            bail!("the plugin collides with: {}", names.join(", "))
        }
        Err(e) => Err(e.into()),
    }
}

fn render(report: &ApplyReport) -> String {
    let mut out = String::new();
    if report.dry_run {
        out.push_str("dry run — nothing written\n");
    } else {
        out.push_str(
            "proposed as drafts — approve them in the UI (Changes); the CLI never approves\n",
        );
    }
    for o in report.objects.iter().chain(&report.hooks) {
        let _ = writeln!(out, "  {:<14} {:<32} {:?}", o.kind, o.slug, o.change);
    }
    if !report.missing.is_empty() {
        let missing: Vec<&str> = report.missing.iter().map(String::as_str).collect();
        let _ = writeln!(
            out,
            "missing configuration: {} — fill the secrets in the UI (Plugins)",
            missing.join(", ")
        );
    }
    out
}
