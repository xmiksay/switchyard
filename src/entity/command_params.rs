//! `command_params` — a command's typed inputs: the `script_params` shape plus `allow_dash` and
//! `pattern`.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "command_params")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub command_id: Uuid,
    pub name: String,
    /// `string` | `integer` | `number` | `boolean` | `array`.
    pub data_type: String,
    pub required: bool,
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub default_value: Option<Json>,
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub enum_values: Option<Json>,
    pub position: i32,
    pub description: String,
    pub allow_dash: bool,
    pub pattern: Option<String>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
