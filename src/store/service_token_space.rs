//! Space system tokens (identity §2, roadmap 2d) — split from `service_token.rs` to keep it under
//! the line cap. Issued by an `admin` for an explicit list of space endpoints, always expiring,
//! never the control plane; no person stands behind one, so it carries no permission snapshot and
//! no delegation.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, Set, TransactionTrait,
};
use uuid::Uuid;

use crate::entity::{endpoints, service_token_endpoints, service_tokens};
use crate::model::Slug;

use super::service_token::{
    MintedServiceToken, ServiceTokenRecord, display_prefix, generate_plaintext, to_model,
};
use super::{ServiceTokenStore, StoreError, db_err, sha256_hex};

impl ServiceTokenStore {
    /// Mints a space system token (identity §2, roadmap 2d) issued by admin `issued_by` (`None`:
    /// the CLI): an
    /// explicit, non-empty list of space endpoints, a mandatory expiry, never the control plane.
    /// A personal or unknown endpoint, or no endpoint at all, is [`StoreError::Conflict`].
    pub async fn mint_space(
        &self,
        issued_by: Option<Uuid>,
        label: String,
        expires_at: DateTime<Utc>,
        endpoints: BTreeSet<Slug>,
    ) -> Result<MintedServiceToken, StoreError> {
        if endpoints.is_empty() {
            return Err(StoreError::Conflict(
                "a space token names at least one space endpoint".into(),
            ));
        }
        if expires_at <= Utc::now() {
            return Err(StoreError::Conflict(
                "a space token must expire in the future".into(),
            ));
        }
        let mut endpoint_ids = BTreeSet::new();
        for slug in &endpoints {
            let row = endpoints::Entity::find()
                .filter(endpoints::Column::Slug.eq(slug.as_str()))
                .filter(endpoints::Column::OwnerId.is_null())
                .one(&self.db)
                .await
                .map_err(db_err("service_token::mint_space"))?
                .ok_or_else(|| {
                    StoreError::Conflict(format!("unknown space endpoint {:?}", slug.as_str()))
                })?;
            endpoint_ids.insert(row.id);
        }
        let plaintext = generate_plaintext();
        let id = Uuid::new_v4();
        let txn = self
            .db
            .begin()
            .await
            .map_err(db_err("service_token::mint_space"))?;
        service_tokens::ActiveModel {
            id: Set(id),
            token_hash: Set(sha256_hex(plaintext.as_bytes())),
            token_prefix: Set(display_prefix(&plaintext)),
            scope_kind: Set("space".to_owned()),
            owner_id: Set(None),
            issued_by: Set(issued_by),
            label: Set(label),
            restricted: Set(true),
            control_plane: Set(false),
            last_used_at: Set(None),
            expires_at: Set(Some(expires_at.into())),
            revoked_at: Set(None),
            ..Default::default()
        }
        .insert(&txn)
        .await
        .map_err(db_err("service_token::mint_space"))?;
        for endpoint_id in &endpoint_ids {
            service_token_endpoints::ActiveModel {
                service_token_id: Set(id),
                endpoint_id: Set(*endpoint_id),
            }
            .insert(&txn)
            .await
            .map_err(db_err("service_token::mint_space"))?;
        }
        txn.commit()
            .await
            .map_err(db_err("service_token::mint_space"))?;
        let record = self
            .get_by_id(id)
            .await?
            .ok_or_else(|| StoreError::Internal("service token disappeared after insert".into()))?;
        Ok(MintedServiceToken { record, plaintext })
    }

    /// Every space system token, oldest first.
    pub async fn list_space(&self) -> Result<Vec<ServiceTokenRecord>, StoreError> {
        let rows = service_tokens::Entity::find()
            .filter(service_tokens::Column::OwnerId.is_null())
            .order_by_asc(service_tokens::Column::CreatedAt)
            .all(&self.db)
            .await
            .map_err(db_err("service_token::list_space"))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let endpoints = self.load_endpoint_grants(row.id).await?;
            out.push(to_model(row, endpoints));
        }
        Ok(out)
    }
}
