//! `change_sets` — the audit row of every decision over a set of pending versions.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "change_sets")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// `approved` | `rejected` | `discarded`.
    pub decision: String,
    pub set_hash: String,
    pub decided_by: Option<Uuid>,
    pub decided_at: DateTimeWithTimeZone,
    pub four_eyes: bool,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
