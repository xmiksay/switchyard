//! `GET /api/plugins`, `GET /api/plugins/presets`, `GET /api/plugins/{slug}`,
//! `POST /api/plugins/{slug}/apply?dry_run=` and `DELETE /api/plugins/{slug}` (roadmap Fáze 5).
//!
//! Session only, like every `/api` route. Every `member` reads the catalog, what is installed and
//! the presets; installing, updating, configuring and uninstalling are `admin`'s
//! (`authz::can_manage_plugins`) — everyone else gets the `404` of a route that does not exist.
//! A `token` config's value is write-only: it comes in the apply body and is only ever shown as
//! `has_value` (I4). A collision is `409 {"error": "plugin_conflict", "conflicts": […]}`.

use std::collections::BTreeMap;

use axum::extract::{Path, Query, RawQuery, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::authz;
use crate::model::{Slug, Verify};
use crate::plugin::{self, ApplyInput, PluginError, SecretInput, catalog};
use crate::secret::Secret;
use crate::server::state::AppState;

use super::list_page::{self, Listed, tagged_keys};
use super::list_query::{ListQuery, Page};
use super::plugins_views::{self as views, PluginDetail, PluginSummary};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/plugins", get(list))
        .route("/plugins/presets", get(presets))
        .route("/plugins/{slug}", get(detail).delete(uninstall))
        .route("/plugins/{slug}/apply", post(apply))
}

fn not_found() -> ApiError {
    ApiError::NotFound("not found".into())
}

fn read(caller: &Caller) -> Result<(), ApiError> {
    authz::can_read_plugins(&caller.principal).map_err(|_| not_found())
}

fn manage(caller: &Caller) -> Result<uuid::Uuid, ApiError> {
    authz::can_manage_plugins(&caller.principal).map_err(|_| not_found())
}

fn parse(slug: &str) -> Result<Slug, ApiError> {
    slug.parse().map_err(|_| not_found())
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<PluginSummary>>, ApiError> {
    read(&caller)?;
    let q = ListQuery::from_raw(&PluginSummary::SPEC, raw.as_deref())?;
    let keep = tagged_keys(&state, crate::model::TagKind::Plugin, &q).await?;
    let mut all = views::summaries(&state).await?;
    if let Some(keep) = keep {
        all.retain(|p| keep.contains(&p.slug));
    }
    Ok(Json(list_page::apply(&q, all)))
}

#[derive(Debug, Serialize)]
struct PresetView {
    plugin: String,
    name: String,
    verify: Verify,
}

/// Every built-in plugin's hook presets, for "load a preset" in the hook form — no install
/// needed.
async fn presets(caller: Caller) -> Result<Json<Vec<PresetView>>, ApiError> {
    read(&caller)?;
    let mut out = Vec::new();
    for (name, entry) in &catalog::shared().entries {
        for (preset, verify) in &entry.manifest.hook_presets {
            out.push(PresetView {
                plugin: name.clone(),
                name: preset.clone(),
                verify: verify
                    .clone()
                    .normalize()
                    .unwrap_or_else(|_| verify.clone()),
            });
        }
    }
    Ok(Json(out))
}

async fn detail(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<PluginDetail>, ApiError> {
    read(&caller)?;
    views::detail(&state, &parse(&slug)?)
        .await?
        .map(Json)
        .ok_or_else(not_found)
}

#[derive(Debug, Default, Deserialize)]
struct DryRun {
    #[serde(default)]
    dry_run: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyBody {
    #[serde(default)]
    params: BTreeMap<String, String>,
    #[serde(default)]
    secrets: BTreeMap<String, SecretBody>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SecretBody {
    value: Secret,
    #[serde(default)]
    expires_at: Option<DateTime<Utc>>,
}

fn plugin_error(e: PluginError) -> Response {
    match e {
        PluginError::Conflicts(conflicts) => (
            StatusCode::CONFLICT,
            Json(json!({"error": "plugin_conflict", "conflicts": conflicts})),
        )
            .into_response(),
        PluginError::Invalid(errors) => ApiError::Unprocessable(errors).into_response(),
        PluginError::NotInstalled(_) => not_found().into_response(),
        PluginError::Store(e) => ApiError::from_store(e).into_response(),
    }
}

async fn apply(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Query(q): Query<DryRun>,
    Json(body): Json<ApplyBody>,
) -> Result<Response, ApiError> {
    let admin = manage(&caller)?;
    let entry = catalog::shared().get(&slug).ok_or_else(not_found)?;
    let mut secrets = BTreeMap::new();
    for (key, s) in body.secrets {
        if s.value.is_empty() {
            return Err(ApiError::BadRequest(format!(
                "secret {key:?} may not be empty"
            )));
        }
        secrets.insert(
            key,
            SecretInput {
                value: s.value,
                expires_at: s.expires_at,
            },
        );
    }
    let input = ApplyInput {
        params: body.params,
        secrets,
    };
    let result = plugin::apply(
        &state.stores(),
        Some(admin),
        &entry.manifest,
        &entry.yaml,
        input,
        q.dry_run,
    )
    .await;
    Ok(match result {
        Ok(report) => Json(report).into_response(),
        Err(e) => plugin_error(e),
    })
}

async fn uninstall(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Response, ApiError> {
    let admin = manage(&caller)?;
    Ok(
        match plugin::uninstall(&state.stores(), Some(admin), &parse(&slug)?).await {
            Ok(report) => Json(report).into_response(),
            Err(e) => plugin_error(e),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_body_debug_never_prints_a_secret_value() {
        let body: ApplyBody = serde_json::from_value(json!({
            "secrets": {"api": {"value": "plugin-secret-plain"}},
        }))
        .expect("body");
        assert!(!format!("{body:?}").contains("plugin-secret-plain"));
    }
}
