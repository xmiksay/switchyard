//! `instances` — a service bound to an authorization (`NULL` = `none`) and a human-set origin.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "instances")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub scope_kind: String,
    pub owner_id: Option<Uuid>,
    pub slug: String,
    /// `None`: the service was deleted — a broken personal instance.
    pub service_id: Option<Uuid>,
    pub authorization_id: Option<Uuid>,
    #[sea_orm(column_type = "JsonBinary")]
    pub scopes: Json,
    pub audience: Option<String>,
    pub bound_origin: String,
    /// The approved version this space row was materialized from; `NULL` for a personal row.
    pub version_id: Option<Uuid>,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
