//! The Fáze 10 world (`forge_*` tests): a built-in forge plugin installed and approved, an
//! example pack `examples/forge/<plugin>-agent.pack.yaml` imported and approved, and its hook
//! pointed at the handler.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use switchyard::model::Scope;
use switchyard::pack::{self, Pack};
use switchyard::plugin::{self, ApplyInput, SecretInput, catalog};
use switchyard::secret::Secret;

use crate::common::versions;
use crate::nested_support::World;
use crate::trigger_support::{SECRET, TWorld};

/// The plugin's token: the API's `PRIVATE-TOKEN` and the checkout's password.
pub const TOKEN: &str = "glpat-forge-test-token-9931";
/// The bot account the example handlers name.
pub const BOT: &str = "sy-bot";

pub const GITHUB_PACK: &str = include_str!("../../../examples/forge/github-agent.pack.yaml");
pub const GITLAB_PACK: &str = include_str!("../../../examples/forge/gitlab-agent.pack.yaml");

/// Installs the built-in `name` with `params` and the token, and approves it.
pub async fn install(w: &World, name: &str, params: BTreeMap<String, String>) -> Result<()> {
    let catalog = catalog::load();
    let entry = catalog.entries.get(name).context("built in")?;
    let secrets = BTreeMap::from([(
        "token".to_owned(),
        SecretInput {
            value: Secret::for_tests(TOKEN),
            expires_at: None,
        },
    )]);
    plugin::apply(
        &w.stores,
        Some(w.admin_id),
        &entry.manifest,
        &entry.yaml,
        ApplyInput { params, secrets },
        false,
    )
    .await
    .map_err(|e| anyhow::anyhow!("{name}: {e}"))?;
    versions::approve_all(&w.stores, w.admin_id).await
}

/// Validates, imports and approves `p` as space drafts.
pub async fn import(w: &World, p: &Pack) -> Result<()> {
    pack::validate(p).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    pack::import(&w.stores, p, false, Scope::Space, Some(w.admin_id)).await?;
    versions::approve_all(&w.stores, w.admin_id).await
}

/// Points `hook` at `script` with the test secret, one run at a time, enabled.
pub async fn enable_hook(w: &TWorld, hook: &str, script: &str) -> Result<()> {
    let path = format!("/api/hooks/{hook}");
    let (status, view) = w
        .json(Method::GET, &path, None, Some(&w.admin_cookie), None)
        .await;
    anyhow::ensure!(status == StatusCode::OK, "{view:?}");
    let body = json!({"verify": view["verify"], "script": script, "secret": SECRET,
                      "enabled": true, "limits": {"max_concurrent": 1}});
    let (status, view) = w
        .json(Method::PUT, &path, None, Some(&w.admin_cookie), Some(body))
        .await;
    anyhow::ensure!(status == StatusCode::OK, "{view:?}");
    Ok(())
}

/// A GitLab delivery (`x-gitlab-token`) of `kind` with id `id`, processed; the handler's value.
pub async fn gitlab_event(w: &TWorld, id: &str, kind: &str, body: Value) -> Result<Value> {
    let bytes = serde_json::to_vec(&body)?;
    let headers = [
        ("x-gitlab-token", SECRET),
        ("x-gitlab-event-uuid", id),
        ("x-gitlab-event", kind),
    ];
    let (status, resp, _) = w
        .deliver("gitlab-events", &headers, Some("application/json"), bytes)
        .await;
    anyhow::ensure!(status == StatusCode::ACCEPTED, "{status} {resp:?}");
    handled(w, "gitlab-events", id).await
}

/// Drains the queue; the value of `hook`'s delivery `id`.
pub async fn handled(w: &TWorld, hook: &str, id: &str) -> Result<Value> {
    switchyard::server::triggers::dispatcher::drain(&w.state).await;
    let d = w
        .deliveries(hook)
        .await
        .into_iter()
        .find(|d| d.delivery_id == id)
        .context("the delivery")?;
    anyhow::ensure!(d.status == "succeeded", "{d:?}");
    let run = w.run(d.run_id.context("a run")?).await;
    run.output_redacted.context("a value")
}
pub mod gitlab;
