//! `runners` — registered runner daemons (roadmap Fáze 6) and the k8s pool's system row (Fáze 9,
//! `kind = k8s`, no token). The token is only ever a hash.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "runners")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub name: String,
    pub scope_kind: String,
    pub owner_id: Option<Uuid>,
    pub kind: String,
    pub labels: Json,
    pub token_hash: Option<String>,
    pub token_prefix: String,
    pub token_expires_at: Option<DateTimeWithTimeZone>,
    pub pending_token_hash: Option<String>,
    pub pending_token_expires_at: Option<DateTimeWithTimeZone>,
    pub revoked_at: Option<DateTimeWithTimeZone>,
    pub created_by: Option<Uuid>,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
    pub last_seen_at: Option<DateTimeWithTimeZone>,
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub last_hello: Option<Json>,
    /// The protocol version of its last refused `hello` (m0029, #88); cleared by an accepted one.
    pub refused_protocol: Option<i32>,
    pub refused_at: Option<DateTimeWithTimeZone>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
