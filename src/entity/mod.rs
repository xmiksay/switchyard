//! Hand-written SeaORM entities, one module per table. `sea_orm` is a leaf dependency of
//! this module (plus [`crate::migration`] and [`crate::store`]) — nothing above `store`
//! ever sees `entity::Model` directly.
//!
//! Every `JSONB` column — the plan's `TEXT[]` array columns included — is typed as
//! [`sea_orm::entity::prelude::Json`] (`serde_json::Value`) here. `Vec<String>` would be
//! the more precise type for a column like `origin_allowlist`, but `sea-orm`'s Postgres
//! array (de)serialization needs the `postgres-array` feature, which `Cargo.toml`
//! does not enable; `sea_query::Value::Json` is hard-coded to
//! `serde_json::Value` regardless. Entities stay dumb row mirrors — [`crate::store`]
//! converts into the typed [`crate::model`] shapes the rest of the crate sees.
//!
//! Relations are declared wherever the schema has a real foreign key (a `belongs_to` on
//! the owning side, with a reciprocal `has_many` on tables the plan groups as one
//! aggregate — `services`/`api_calls`/`api_call_params`,
//! `scripts`/`script_params`, `endpoints`/`endpoint_aliases`,
//! `runs`/`run_calls`). Pure lookup and join tables (sessions, tokens, oauth bookkeeping,
//! tag joins) only declare the `belongs_to` side; nothing yet needs to eager-load from
//! their parent, and adding it speculatively would be scaffolding ahead of a caller.

pub mod api_call_params;
pub mod api_call_tags;
pub mod api_calls;
pub mod authorizations;
pub mod change_sets;
pub mod command_env_from;
pub mod command_params;
pub mod command_setup_instances;
pub mod commands;
pub mod endpoint_aliases;
pub mod endpoint_items;
pub mod endpoints;
pub mod external_apps;
pub mod grants;
pub mod hook_deliveries;
pub mod hooks;
pub mod instances;
pub mod meta;
pub mod oauth_clients;
pub mod oauth_codes;
pub mod oauth_consent_requests;
pub mod oauth_consents;
pub mod oauth_tokens;
pub mod plugins;
pub mod run_calls;
pub mod runners;
pub mod runs;
pub mod schedule_firings;
pub mod schedules;
pub mod scope_vars;
pub mod script_commands;
pub mod script_endpoints;
pub mod script_instances;
pub mod script_params;
pub mod script_tags;
pub mod scripts;
pub mod service_token_endpoints;
pub mod service_tokens;
pub mod services;
pub mod sessions;
pub mod tags;
pub mod users;
pub mod version_pins;
pub mod versions;
