//! `grants` — an IdP refresh token held on a user's behalf (identity §2): `session` (2a), `mcp`
//! (2b) and `trigger` (Fáze 3). `refresh_token` is sealed (`secret::SecretBackend`, AAD
//! `grants\0refresh_token\0<id>`); `access_expires_at` is when the next use refreshes it.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "grants")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub user_id: Uuid,
    /// `session` | `mcp` | `trigger`.
    pub kind: String,
    /// Set exactly for an `mcp` grant: the OAuth client it was consented to.
    pub oauth_client_id: Option<Uuid>,
    #[sea_orm(column_type = "JsonBinary")]
    pub refresh_token: Json,
    pub access_expires_at: DateTimeWithTimeZone,
    pub last_refreshed_at: Option<DateTimeWithTimeZone>,
    pub created_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
