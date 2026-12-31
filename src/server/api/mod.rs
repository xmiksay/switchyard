//! The read-write admin JSON API: CRUD over every definition aggregate, plus the
//! read-only surfaces (health, `me`, runs, a resolved endpoint's plan) and the two test-run
//! routes that execute a definition for real and show its raw and projected output side by side.
//!
//! **Every route here is session-only** — the SPA's — and authorization is per route through
//! [`access`] (`crate::authz`): space objects are readable by every `member` and writable only
//! by `editor` and `admin` — as drafts only (`drafts`, roadmap 2c), approved through
//! `changes`; personal objects belong to their owner (an `admin` may read them). The
//! [`Caller`] extractor (`server::identity`) resolves only from the session cookie and never
//! inspects `Authorization`, so a bearer token cannot reach a handler here at all. The one
//! exception is `/api/v1/*` ([`v1`]), the 2d endpoint API: bearer only, never the cookie.
//!
//! Module layout: [`dto`] (wire shapes, reusing `pack::Pack*` types), [`convert`]
//! (`model::` <-> those shapes, `pack::convert` with plain-message errors), [`validate_write`] (the pre-write
//! `pack::validate` gate), [`test_run`] (shared plumbing for the two test-run routes), [`packs`]
//! (`GET /api/endpoints/{slug}/pack`, `POST /api/packs/import` — export/import over HTTP,
//! sharing `pack::` with the CLI), then one file per resource.

// Several of these are `pub(crate)`, not private: `server::mcp::control` (the MCP control-plane
// tool surface — bare `POST /mcp`) reuses their `_for_owner`/`find` functions, DTOs and
// validation directly rather than re-implementing the definition CRUD/test-run pipeline a
// second time. See each module's own doc for the specific functions it exposes for that reuse.
pub(crate) mod access;
pub(crate) mod agent_memory;
mod agent_memory_changes;
mod agent_memory_preview;
mod agent_memory_views;
mod agent_sessions;
pub(crate) mod agent_sessions_core;
pub(crate) mod agents;
pub(crate) mod agents_run;
pub(crate) mod api_calls;
pub(crate) mod authorizations;
mod changes;
pub(crate) mod commands;
pub(crate) mod commands_run;
pub(crate) mod convert;
mod draft_command;
mod draft_run;
pub(crate) mod drafts;
pub(crate) mod dto;
pub(crate) mod endpoints;
mod errors;
mod errors_cause;
pub(crate) mod errors_state;
mod errors_state_cache;
mod errors_tags;
mod errors_view;
mod expiring;
mod expiring_view;
pub(crate) mod external_apps;
mod grants;
mod runners;
mod runs_output;

mod health;
mod hook_deliveries;
mod hooks;
pub(crate) mod instances;
pub(crate) mod list_facets;
mod list_index;
#[cfg(test)]
mod list_meta;
pub(crate) mod list_page;
pub(crate) mod list_query;
mod list_specs;
mod list_specs_meta;
mod list_specs_ops;
mod me;
pub(crate) mod object_tags;
mod object_tags_key;
mod packs;
mod plugins;
mod plugins_views;
mod rejection;
mod replay;
pub(crate) mod runs;
mod runs_query;
mod schedules;
pub(crate) mod script_state;
mod script_state_args;
mod script_state_partitions;
pub(crate) mod script_state_views;
pub(crate) mod scripts;
pub(crate) mod services;
mod space;
mod space_bindings;
pub(crate) mod tags;
pub(crate) mod test_run;
mod test_run_views;
mod tokens;
mod triggers;
mod v1;
pub(crate) mod validate_write;
pub(crate) mod vars;

use axum::Router;
use axum::routing::get;

use super::error::ApiError;
use super::identity::Caller;
use super::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/health", get(health::health))
        .route("/me", get(me::me))
        .merge(services::router())
        .merge(external_apps::router())
        .merge(authorizations::router())
        .merge(instances::router())
        .merge(grants::router())
        .merge(api_calls::router())
        .merge(scripts::router())
        .merge(commands::router())
        .merge(agents::router())
        .merge(agent_sessions::router())
        .merge(agent_memory::router())
        .merge(runners::router())
        .merge(vars::router())
        .merge(script_state::router())
        .merge(runs_output::router())
        .merge(endpoints::router())
        .merge(tags::router())
        .merge(object_tags::router())
        .merge(runs::router())
        .merge(tokens::router())
        .merge(expiring::router())
        .merge(errors::router())
        .merge(packs::router())
        .merge(changes::router())
        .merge(hooks::router())
        .merge(schedules::router())
        .merge(plugins::router())
        .merge(list_facets::router())
        // The SPA's routes only: `/api/v1` keeps its own refusal shape.
        .layer(axum::middleware::map_response(rejection::json_rejections))
        .merge(v1::router())
}
