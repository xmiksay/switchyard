//! `schedules` — a cron trigger (roadmap Fáze 3): `cron` in `timezone` starts the approved script
//! `script_id` with `args`. `next_run_at` is set exactly while it is enabled.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "schedules")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub slug: String,
    pub scope_kind: String,
    pub owner_id: Option<Uuid>,
    pub description: Option<String>,
    pub script_id: Option<Uuid>,
    #[sea_orm(column_type = "JsonBinary")]
    pub args: Json,
    pub cron: String,
    pub timezone: String,
    pub enabled: bool,
    pub next_run_at: Option<DateTimeWithTimeZone>,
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
