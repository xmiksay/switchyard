//! Service and space system tokens as the expiry report (#66) sees them: one query per scope,
//! filtered in SQL to unrevoked tokens with an expiry — no endpoint grants, which the report does
//! not show, and never the hash.

use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};
use uuid::Uuid;

use crate::entity::service_tokens;

use super::{ServiceTokenStore, StoreError, db_err};

/// An unrevoked token with an expiry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenExpiry {
    pub id: Uuid,
    pub label: String,
    pub expires_at: DateTime<Utc>,
}

impl ServiceTokenStore {
    /// `owner`'s expiring tokens; `None`: the space system tokens (`owner_id IS NULL`).
    pub async fn expiring(&self, owner: Option<Uuid>) -> Result<Vec<TokenExpiry>, StoreError> {
        let owned = match owner {
            Some(id) => service_tokens::Column::OwnerId.eq(id),
            None => service_tokens::Column::OwnerId.is_null(),
        };
        let rows = service_tokens::Entity::find()
            .filter(owned)
            .filter(service_tokens::Column::RevokedAt.is_null())
            .filter(service_tokens::Column::ExpiresAt.is_not_null())
            .order_by_asc(service_tokens::Column::ExpiresAt)
            .order_by_asc(service_tokens::Column::Id)
            .all(&self.db)
            .await
            .map_err(db_err("service_token::expiring"))?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                Some(TokenExpiry {
                    expires_at: r.expires_at?.with_timezone(&Utc),
                    id: r.id,
                    label: r.label,
                })
            })
            .collect())
    }
}
