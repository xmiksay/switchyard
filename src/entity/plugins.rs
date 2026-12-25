//! `plugins` — an installed plugin (roadmap Fáze 5). See `migration::m0002_definitions`.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "plugins")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub scope_kind: String,
    pub owner_id: Option<Uuid>,
    pub slug: String,
    pub version: String,
    /// The manifest YAML it was last applied from.
    pub manifest: String,
    /// Non-secret parameters (`{"base_url": "…"}`).
    #[sea_orm(column_type = "JsonBinary")]
    pub params: Json,
    /// `installed` | `uninstalling`.
    pub status: String,
    pub updated_by: Option<Uuid>,
    pub installed_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
