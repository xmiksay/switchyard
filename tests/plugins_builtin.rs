//! Fáze 5 "Hotovo" for every built-in plugin: it validates, installs into a clean database (as
//! drafts), and once approved its endpoint plans and a handler calling its normalizer passes the
//! static trigger check.

mod common;
mod fixture;
mod nested_support;
mod plugin_support;
mod trigger_support;

use anyhow::{Context, Result};
use serde_json::json;

use switchyard::model::{Scope, TriggerKind};
use switchyard::plugin::{self, ApplyInput, catalog};
use switchyard::resolve::{build_plan, build_script_plan};

use common::versions;
use nested_support::world;
use plugin_support::slug;
use trigger_support::script;

#[tokio::test]
async fn every_built_in_plugin_installs_plans_and_checks() -> Result<()> {
    let catalog = catalog::load();
    assert!(catalog.broken.is_empty(), "{:?}", catalog.broken);
    let names: Vec<&String> = catalog.entries.keys().collect();
    assert_eq!(names, ["github", "gitlab", "slack", "telegram"]);
    for (name, entry) in &catalog.entries {
        let Some(w) = world(&[]).await? else {
            return Ok(());
        };
        let report = plugin::apply(
            &w.stores,
            Some(w.admin_id),
            &entry.manifest,
            &entry.yaml,
            ApplyInput::default(),
            false,
        )
        .await
        .map_err(|e| anyhow::anyhow!("{name}: {e}"))?;
        assert!(report.missing.contains("token"), "{name}: {report:?}");
        let source = format!(
            "endpoint(\"{name}\", \"{name}-normalize\", #{{ \"event\": json_stringify(event())? }}).await?"
        );
        let handler = script(Scope::Space, "handler", &source, &[], &[name.as_str()]);
        versions::propose(&w.stores, w.admin_id, vec![versions::script(&handler)]).await?;
        versions::approve_all(&w.stores, w.admin_id).await?;

        let plan = build_plan(&w.stores, Scope::Space, &slug(name))
            .await
            .with_context(|| format!("{name}: the endpoint plans"))?;
        assert!(
            plan.tools
                .iter()
                .any(|t| t.name == format!("{name}-normalize")),
            "{name}"
        );
        let package = build_script_plan(&w.stores, Scope::Space, &slug("handler")).await?;
        let problems =
            switchyard::trigger::check::check(&package, TriggerKind::Hook, &json!({}), false);
        assert!(problems.is_empty(), "{name}: {problems:?}");
        let hook = w
            .stores
            .hook()
            .get(&slug(&format!(
                "{name}-{}",
                if name == "telegram" {
                    "updates"
                } else {
                    "events"
                }
            )))
            .await?
            .with_context(|| format!("{name}: its hook"))?;
        assert!(!hook.enabled && !hook.has_secret);
    }
    Ok(())
}
