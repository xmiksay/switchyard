//! `external_apps` — an IdP (or, later, forge) registration switchyard acts as a client of
//! (identity §3). `client_secret` is sealed. `login` is reserved for the built-in login IdP app.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "external_apps")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub scope_kind: String,
    pub owner_id: Option<Uuid>,
    pub slug: String,
    pub kind: String,
    pub issuer: String,
    pub client_id: String,
    pub client_auth: String,
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub client_secret: Option<Json>,
    /// The approved version this space row was materialized from; `NULL` for a personal row.
    pub version_id: Option<Uuid>,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
