//! `hooks` — an inbound webhook (roadmap Fáze 3): `POST /hooks/{slug}`, verified by `verify` and
//! the sealed `secret`, starts the approved script `script_id` (`NULL`: the script was deleted).

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "hooks")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub slug: String,
    pub scope_kind: String,
    pub owner_id: Option<Uuid>,
    pub description: Option<String>,
    pub script_id: Option<Uuid>,
    #[sea_orm(column_type = "JsonBinary")]
    pub verify: Json,
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub secret: Option<Json>,
    pub max_payload_bytes: i32,
    pub max_concurrent: i32,
    pub max_pending: i32,
    pub max_attempts: i32,
    pub enabled: bool,
    /// Why the trigger may not fire (a JSON array of strings); empty when it may.
    #[sea_orm(column_type = "JsonBinary")]
    pub problems: Json,
    pub source_plugin_id: Option<Uuid>,
    pub created_by: Option<Uuid>,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
