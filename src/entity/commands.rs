//! `commands` — shell lines a runner runs as a tool (roadmap Fáze 4, Fáze 6). `script` is a JSON
//! array of lines, `env` a JSON object of static variables, `runner_labels` the runner selector.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "commands")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// `space` | `user` — see `model::Scope`.
    pub scope_kind: String,
    pub owner_id: Option<Uuid>,
    pub slug: String,
    /// The approved version this space row was materialized from.
    pub version_id: Option<Uuid>,
    pub description: Option<String>,
    pub script: Json,
    pub env: Json,
    /// The scope variables it names (Fáze 12): a JSON array of names.
    pub vars: Json,
    pub runner_labels: Json,
    /// The image it runs in on the k8s pool (Fáze 9; space only).
    pub runner_image: Option<String>,
    pub max_duration_ms: i32,
    pub queue_ttl_ms: i32,
    pub max_output_bytes: i32,
    pub setup: Json,
    pub output_schema: Json,
    pub state: Json,
    /// `read` | `write` (m0018): the definer's declaration, checked against endpoint ceilings.
    pub access: String,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
