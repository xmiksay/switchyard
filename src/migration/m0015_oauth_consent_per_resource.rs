//! m0015 — a remembered OAuth consent is kept per RFC 8707 resource (roadmap Fáze 11 review).
//!
//! **`oauth_consents`** is unique on `(user_id, client_id, resource)` instead of
//! `(user_id, client_id)`: approving a client for `/mcp/b` no longer forgets its consent for
//! `/mcp/a`, so a client switching between endpoints is not asked again each time. `NULLS NOT
//! DISTINCT` keeps one row for the resource-less consent (all of `/mcp`) too.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0015_oauth_consent_per_resource"
    }
}

const UP: &[&str] = &[
    "DROP INDEX ux_oauth_consents_user_client",
    "CREATE UNIQUE INDEX ux_oauth_consents_user_client_resource \
     ON oauth_consents (user_id, client_id, resource) NULLS NOT DISTINCT",
];

// Going back to one consent per client keeps the last approved row of each pair (a repeated
// consent restamps `created_at`).
const DOWN: &[&str] = &[
    "DELETE FROM oauth_consents c USING oauth_consents n \
     WHERE c.user_id = n.user_id AND c.client_id = n.client_id \
       AND (c.created_at, c.id) < (n.created_at, n.id)",
    "DROP INDEX ux_oauth_consents_user_client_resource",
    "CREATE UNIQUE INDEX ux_oauth_consents_user_client ON oauth_consents (user_id, client_id)",
];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, UP).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, DOWN).await
    }
}
