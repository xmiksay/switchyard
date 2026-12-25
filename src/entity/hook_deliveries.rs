//! `hook_deliveries` — one accepted delivery of a hook: the dispatcher's queue (`pending` +
//! `next_attempt_at`) and its history (`succeeded` / `failed` / `refused`, the last run).

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "hook_deliveries")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub hook_id: Uuid,
    pub delivery_id: String,
    pub event_type: Option<String>,
    pub received_at: DateTimeWithTimeZone,
    /// Only the allowlisted headers, lower-cased.
    #[sea_orm(column_type = "JsonBinary")]
    pub headers: Json,
    /// The parsed JSON body, or a string for any other UTF-8 body.
    #[sea_orm(column_type = "JsonBinary")]
    pub body: Json,
    /// `pending` | `running` | `succeeded` | `failed` | `refused`.
    pub status: String,
    pub attempts: i32,
    pub next_attempt_at: Option<DateTimeWithTimeZone>,
    pub run_id: Option<Uuid>,
    pub error: Option<String>,
    pub finished_at: Option<DateTimeWithTimeZone>,
    /// `sha256(body)` for a hook without a signed timestamp (deduped on, Rozhodnutí 3/O5), else `NULL`.
    pub body_sha256: Option<String>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
