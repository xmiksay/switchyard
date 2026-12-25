//! `commands` — a program the server runs as a tool (roadmap Fáze 4). `argv` is a JSON array
//! of strings (the template), `env` a JSON object of static variables.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "commands")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// `space` | `user` — see `model::Scope` (only `space` is written today).
    pub scope_kind: String,
    pub owner_id: Option<Uuid>,
    pub slug: String,
    /// The approved version this space row was materialized from.
    pub version_id: Option<Uuid>,
    pub description: Option<String>,
    pub argv: Json,
    pub env: Json,
    pub max_duration_ms: i32,
    pub queue_ttl_ms: i32,
    pub max_output_bytes: i32,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
