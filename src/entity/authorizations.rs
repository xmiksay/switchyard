//! `authorizations` — how a token is obtained (identity §3): `delegated`, `app`, `token`.
//! `credential` (a `token` value) is sealed.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "authorizations")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub scope_kind: String,
    pub owner_id: Option<Uuid>,
    pub slug: String,
    pub kind: String,
    pub flow: Option<String>,
    pub external_app_id: Option<Uuid>,
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub credential: Option<Json>,
    pub header_name: String,
    pub value_template: String,
    /// `header` | `path_prefix` (Rozhodnutí 5/O3, `token` only).
    pub placement: String,
    pub expires_at: Option<DateTimeWithTimeZone>,
    pub revoked_at: Option<DateTimeWithTimeZone>,
    /// The approved version this space row was materialized from; `NULL` for a personal row.
    pub version_id: Option<Uuid>,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
