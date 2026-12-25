//! `schedule_firings` — every due time of a schedule, once: `started` / `manual` (with its run),
//! `skipped` (the previous run still ran), `missed` (the server was down), `refused`.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "schedule_firings")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub schedule_id: Uuid,
    pub scheduled_for: DateTimeWithTimeZone,
    pub fired_at: DateTimeWithTimeZone,
    pub status: String,
    pub run_id: Option<Uuid>,
    pub error: Option<String>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
