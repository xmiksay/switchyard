//! SeaORM migrations, run by `switchyard migrate` and automatically at server startup under a
//! Postgres advisory lock ([`crate::db::run_migrations_locked`]).
//!
//! **A squashed baseline.** switchyard does not migrate api2mcp data (roadmap: "Databáze se
//! nemigruje"); Fáze 2 recreates the database with scopes. The migrations below replace
//! everything before them. Because the Fáze 2 sub-phases ship together, 2b–2d may still edit this
//! baseline in place; the usual append-only rule applies from switchyard's first release on.
//!
//! Raw SQL throughout: the schema leans on `CHECK`s, partial and `NULLS NOT DISTINCT` indexes the
//! schema builder cannot express, and one file reads more plainly than builder chains.

use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

mod m0001_identity;
mod m0002_definitions;
mod m0003_endpoints;
mod m0004_runs_state;
mod m0005_versions;
mod m0006_triggers;
mod m0007_commands;
mod m0008_runners;
mod m0009_agents;
mod m0010_agent_sessions;
mod m0011_k8s;
mod m0012_script_output_schema;
mod m0013_script_output_schema_required;
mod m0014_oauth_consent_resource;
mod m0015_oauth_consent_per_resource;
mod m0016_scope_vars;
mod m0017_vars_replace_env_from;
mod m0018_declared_access;
mod m0019_run_inputs;
mod m0020_tag_store;
mod m0021_tag_plugins_vars;
mod m0022_oauth_code_family;
mod m0023_oauth_tokens_user_family;
mod m0024_state_changes;
pub(crate) mod m0025_error_indexes;
mod m0026_orphan_state_layers;
mod m0027_oauth_tokens_family;
pub(crate) mod m0028_error_failed_at;
mod m0029_runner_refused_protocol;
mod m0030_run_visibility_indexes;
mod m0031_agent_memory;

pub use sea_orm_migration::MigratorTrait;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> {
        vec![
            Box::new(m0001_identity::Migration),
            Box::new(m0002_definitions::Migration),
            Box::new(m0003_endpoints::Migration),
            Box::new(m0004_runs_state::Migration),
            Box::new(m0005_versions::Migration),
            Box::new(m0006_triggers::Migration),
            Box::new(m0007_commands::Migration),
            Box::new(m0008_runners::Migration),
            Box::new(m0009_agents::Migration),
            Box::new(m0010_agent_sessions::Migration),
            Box::new(m0011_k8s::Migration),
            Box::new(m0012_script_output_schema::Migration),
            Box::new(m0013_script_output_schema_required::Migration),
            Box::new(m0014_oauth_consent_resource::Migration),
            Box::new(m0015_oauth_consent_per_resource::Migration),
            Box::new(m0016_scope_vars::Migration),
            Box::new(m0017_vars_replace_env_from::Migration),
            Box::new(m0018_declared_access::Migration),
            Box::new(m0019_run_inputs::Migration),
            Box::new(m0020_tag_store::Migration),
            Box::new(m0021_tag_plugins_vars::Migration),
            Box::new(m0022_oauth_code_family::Migration),
            Box::new(m0023_oauth_tokens_user_family::Migration),
            Box::new(m0024_state_changes::Migration),
            Box::new(m0025_error_indexes::Migration),
            Box::new(m0026_orphan_state_layers::Migration),
            Box::new(m0027_oauth_tokens_family::Migration),
            Box::new(m0028_error_failed_at::Migration),
            Box::new(m0029_runner_refused_protocol::Migration),
            Box::new(m0030_run_visibility_indexes::Migration),
            Box::new(m0031_agent_memory::Migration),
        ]
    }
}

/// Runs `statements` in order on the migration's connection.
async fn run_all(manager: &SchemaManager<'_>, statements: &[&str]) -> Result<(), DbErr> {
    let conn = manager.get_connection();
    for sql in statements {
        conn.execute_unprepared(sql).await?;
    }
    Ok(())
}
