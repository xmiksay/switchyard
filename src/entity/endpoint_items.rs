//! `endpoint_items` — what an endpoint exposes: whole instances, scripts and nested endpoints,
//! in order.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "endpoint_items")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub endpoint_id: Uuid,
    pub position: i32,
    /// `instance` | `script` | `endpoint` | `command`.
    pub kind: String,
    pub instance_id: Option<Uuid>,
    pub script_id: Option<Uuid>,
    pub nested_endpoint_id: Option<Uuid>,
    pub command_id: Option<Uuid>,
    pub skill_id: Option<Uuid>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
