//! Scope-free endpoint lookups by id/slug over a plain connection — what `store::service_token`
//! needs for its grant list. Split from `endpoint.rs` to keep it under the line cap.

use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter};
use uuid::Uuid;

use crate::entity::endpoints;
use crate::model::Slug;

use super::{EndpointStore, StoreError, db_err, parse_slug};

impl EndpointStore {
    /// An endpoint `user_id` can see by scope alone (the space, or their own personal space) —
    /// what a service token's grant list may name. Another user's personal endpoint is
    /// `NotFound`, so minting does not reveal it exists.
    pub(crate) async fn id_visible_to(
        db: &DatabaseConnection,
        user_id: Uuid,
        slug: &Slug,
    ) -> Result<Uuid, StoreError> {
        endpoints::Entity::find()
            .filter(endpoints::Column::Slug.eq(slug.as_str()))
            .filter(
                sea_orm::Condition::any()
                    .add(endpoints::Column::OwnerId.is_null())
                    .add(endpoints::Column::OwnerId.eq(user_id)),
            )
            .one(db)
            .await
            .map_err(db_err("endpoint::id_visible_to"))?
            .map(|r| r.id)
            .ok_or(StoreError::NotFound)
    }

    /// The inverse of [`Self::id_by_slug`] — used by `store::service_token` to turn a service
    /// token's `service_token_endpoints` rows back into the `Slug`s its grant list is expressed
    /// in everywhere else in the crate.
    pub(crate) async fn slug_by_id(db: &DatabaseConnection, id: Uuid) -> Result<Slug, StoreError> {
        endpoints::Entity::find_by_id(id)
            .one(db)
            .await
            .map_err(db_err("endpoint::slug_by_id"))?
            .ok_or(StoreError::NotFound)
            .and_then(|row| parse_slug(&row.slug))
    }
}
