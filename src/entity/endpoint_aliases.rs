//! `endpoint_aliases` — rename one method (instance + api_call) or script as seen through one
//! endpoint, without touching the underlying definition's own slug.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "endpoint_aliases")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub endpoint_id: Uuid,
    /// `method` | `script` | `endpoint_tool` | `command`.
    pub target_kind: String,
    pub instance_id: Option<Uuid>,
    pub api_call_id: Option<Uuid>,
    pub script_id: Option<Uuid>,
    pub nested_endpoint_id: Option<Uuid>,
    /// The nested endpoint's tool name, for `endpoint_tool`.
    pub tool: Option<String>,
    pub command_id: Option<Uuid>,
    pub alias: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::endpoints::Entity",
        from = "Column::EndpointId",
        to = "super::endpoints::Column::Id"
    )]
    Endpoint,
}

impl Related<super::endpoints::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Endpoint.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
