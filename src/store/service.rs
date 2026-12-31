//! `services` façade — the upstream API definition: base URL, reachable-origin allowlist
//! (I2), default headers, and the connection-level limits [`crate::runtime::budget`] folds
//! against.
//!
//! `Service::rate_limit_per_min` is `Option<u32>` ("no opinion" means `None`), but the
//! `rate_limit_per_min` column is `NOT NULL INTEGER` — there is no schema-level NULL to
//! round-trip through. `0` is the sentinel for "no opinion" in both directions; a service
//! that genuinely wants to rate-limit itself to zero requests/minute would simply disable
//! itself instead, so the sentinel doesn't collide with a meaningful value.

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, Set,
};
use uuid::Uuid;

use crate::entity::{instances, services};
use crate::model::{Scope, Service, Slug};

use super::conn::{Conn, Writes};
use super::{
    StoreError, db_err, in_scope, json_origin_set, json_string_map, origins_to_json, parse_slug,
    parse_url, slug_taken, string_map_to_json,
};

#[derive(Clone)]
pub struct ServiceStore<C = DatabaseConnection> {
    db: C,
    w: Writes,
}

impl<C: Conn> ServiceStore<C> {
    pub fn new(db: C) -> Self {
        Self {
            db,
            w: Writes::default(),
        }
    }

    pub(crate) fn with_writes(mut self, w: Writes) -> Self {
        self.w = w;
        self
    }

    /// Which scope holds `slug`, if any — slugs are unique per kind across every scope, so this
    /// is the one lookup that needs no scope. Authorization starts here.
    pub async fn scope_of(&self, slug: &Slug) -> Result<Option<Scope>, StoreError> {
        Ok(services::Entity::find()
            .filter(services::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("services::scope_of"))?
            .map(|row| Scope::from_owner(row.owner_id)))
    }

    /// Inserts a new service row. [`StoreError::Conflict`] if `service.scope`/`service.slug`
    /// already has a row — surfacing the unique-index violation as a typed error instead of a
    /// bare [`StoreError::Db`].
    pub async fn create(&self, service: &Service) -> Result<(), StoreError> {
        if let Some(existing) = self.scope_of(&service.slug).await? {
            if existing != service.scope {
                return Err(slug_taken("service", &service.slug));
            }
            return Err(StoreError::Conflict(format!(
                "service {:?} already exists",
                service.slug.as_str()
            )));
        }
        super::pending_slug::ensure_not_pending(
            &self.db,
            service.scope,
            super::pending_slug::Held::Object("service"),
            "service",
            &service.slug,
        )
        .await?;
        let txn = self.db.begin().await.map_err(db_err("service::create"))?;
        to_active_model(service, Uuid::new_v4(), self.w.version_id(service.scope)?)
            .insert(&txn)
            .await
            .map_err(db_err("service::create"))?;
        self.w.bump(&txn, service.scope).await?;
        txn.commit().await.map_err(db_err("service::create"))
    }

    /// Replaces every field of the service identified by `(service.scope, service.slug)`.
    pub async fn update(&self, service: &Service) -> Result<(), StoreError> {
        let id = self.id_by_slug(service.scope, &service.slug).await?;
        let txn = self.db.begin().await.map_err(db_err("service::update"))?;
        let mut active = to_active_model(service, id, self.w.version_id(service.scope)?);
        active.updated_at = Set(Utc::now().into());
        active
            .update(&txn)
            .await
            .map_err(db_err("service::update"))?;
        self.w.bump(&txn, service.scope).await?;
        txn.commit().await.map_err(db_err("service::update"))
    }

    pub async fn get_by_slug(
        &self,
        scope: Scope,
        slug: &Slug,
    ) -> Result<Option<Service>, StoreError> {
        let row = services::Entity::find()
            .filter(in_scope(services::Column::OwnerId, scope))
            .filter(services::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("service::get_by_slug"))?;
        row.map(to_model).transpose()
    }

    pub async fn list(&self, scope: Scope) -> Result<Vec<Service>, StoreError> {
        let rows = services::Entity::find()
            .filter(in_scope(services::Column::OwnerId, scope))
            .order_by_asc(services::Column::Slug)
            .all(&self.db)
            .await
            .map_err(db_err("service::list"))?;
        rows.into_iter().map(to_model).collect()
    }

    pub async fn delete(&self, scope: Scope, slug: &Slug) -> Result<(), StoreError> {
        let id = self.id_by_slug(scope, slug).await?;
        let txn = self.db.begin().await.map_err(db_err("service::delete"))?;
        let in_use = super::in_use_err("service::delete", format!("service {:?}", slug.as_str()));
        // Its space instances go with it (an instance a space endpoint or script lists is
        // `RESTRICT`ed, so that refuses the delete). A personal instance is detached instead
        // (`ON DELETE SET NULL`) and left broken for its owner: no user's object can block the
        // space's admin (roadmap 2b).
        instances::Entity::delete_many()
            .filter(instances::Column::ServiceId.eq(Some(id)))
            .filter(instances::Column::OwnerId.is_null())
            .exec(&txn)
            .await
            .map_err(&in_use)?;
        services::Entity::delete_by_id(id)
            .exec(&txn)
            .await
            .map_err(&in_use)?;
        self.w.bump(&txn, scope).await?;
        txn.commit().await.map_err(db_err("service::delete"))
    }

    /// Resolves a service's primary key from `(scope, slug)` — an internal join helper for
    /// sibling stores (`api_call`, `instance`); a `Uuid` is a plain scalar, never an
    /// `entity::Model`.
    pub(crate) async fn id_by_slug(&self, scope: Scope, slug: &Slug) -> Result<Uuid, StoreError> {
        services::Entity::find()
            .filter(in_scope(services::Column::OwnerId, scope))
            .filter(services::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("service::id_by_slug"))?
            .map(|row| row.id)
            .ok_or(StoreError::NotFound)
    }

    /// Resolves a service's slug from its primary key — the reverse of [`Self::id_by_slug`],
    /// used when a sibling store joins back from a foreign key to build a `model::` type
    /// that only ever carries the slug, never the internal id.
    pub(crate) async fn slug_by_id(&self, id: Uuid) -> Result<Slug, StoreError> {
        let row = services::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(db_err("service::slug_by_id"))?
            .ok_or(StoreError::NotFound)?;
        parse_slug(&row.slug)
    }
}

fn to_active_model(service: &Service, id: Uuid, version_id: Option<Uuid>) -> services::ActiveModel {
    services::ActiveModel {
        id: Set(id),
        version_id: Set(version_id),
        scope_kind: Set(service.scope.kind().as_db().to_owned()),
        owner_id: Set(service.scope.owner_id()),
        slug: Set(service.slug.as_str().to_owned()),
        base_url: Set(service.base_url.to_string()),
        origin_allowlist: Set(origins_to_json(&service.origin_allowlist)),
        default_headers: Set(string_map_to_json(&service.default_headers)),
        timeout_ms: Set(service.timeout_ms as i32),
        max_concurrency: Set(service.max_concurrency as i32),
        rate_limit_per_min: Set(service.rate_limit_per_min.unwrap_or(0) as i32),
        max_response_bytes: Set(service.max_response_bytes as i64),
        ..Default::default()
    }
}

fn to_model(row: services::Model) -> Result<Service, StoreError> {
    Ok(Service {
        scope: Scope::from_owner(row.owner_id),
        slug: parse_slug(&row.slug)?,
        base_url: parse_url(&row.base_url)?,
        origin_allowlist: json_origin_set(&row.origin_allowlist, "services.origin_allowlist")?,
        default_headers: json_string_map(&row.default_headers, "services.default_headers")?,
        timeout_ms: row.timeout_ms as u32,
        max_concurrency: row.max_concurrency as u32,
        rate_limit_per_min: if row.rate_limit_per_min <= 0 {
            None
        } else {
            Some(row.rate_limit_per_min as u32)
        },
        max_response_bytes: row.max_response_bytes as u64,
    })
}
