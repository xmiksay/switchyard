//! `versions` — every version of a space object (roadmap 2c). See `migration::m0005_versions`.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "versions")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub object_id: Uuid,
    /// `external_app` | `authorization` | `service` | `instance` | `script` | `endpoint`.
    pub kind: String,
    pub slug: String,
    /// `pending` | `approved` | `superseded` | `rejected` | `discarded`.
    pub status: String,
    /// A tombstone: approving it deletes the object.
    pub deleted: bool,
    #[sea_orm(column_type = "JsonBinary")]
    pub content: Json,
    pub hash: String,
    /// Sealed secret of a not-yet-approved object (`{kid, nonce, ct}`).
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub sealed: Option<Json>,
    pub expires_at: Option<DateTimeWithTimeZone>,
    pub author_id: Option<Uuid>,
    pub change_set_id: Option<Uuid>,
    /// The plugin this version came from (Fáze 5); not part of the hash.
    pub source_plugin_id: Option<Uuid>,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
