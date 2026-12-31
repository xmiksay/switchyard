//! `instances` façade: a service bound to an authorization (`None` = `none`) and a human-set
//! `bound_origin` (I5). Writes are `pub(crate)`; a pack import creates only authorization-less
//! instances, and wiring a credential up is a signed-in human's job.
//!
//! Both references are checked with `authz::scope_rules` on every write: a space instance names
//! only space objects, a personal instance only its owner's authorization (a space service is
//! fine). A reference into another user's personal space is "not found".
//!
//! A personal instance whose service was deleted stays, *broken* (`service_id IS NULL`,
//! [`Instance::is_broken`]); updating it with a service repairs it.

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
    QueryOrder, Set,
};
use uuid::Uuid;

use crate::authz::scope_rules::Reference;
use crate::entity::{
    authorizations, endpoint_items, endpoints, instances, script_instances, scripts, services,
};
use crate::model::{Instance, Scope, Slug};

use super::conn::{Conn, Writes};
use super::{
    AuthorizationStore, ServiceStore, StoreError, check_reference, db_err, in_scope,
    json_string_array, parse_origin, parse_slug, slug_taken, strings_to_json,
};

/// The row id and scope of an instance's service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstanceService {
    pub id: Uuid,
    pub scope: Scope,
}

/// An instance with the row ids and scopes of what it references, as `resolve` needs them.
#[derive(Debug, Clone)]
pub struct InstanceRow {
    pub instance: Instance,
    /// `None`: the instance is broken (its service was deleted).
    pub service: Option<InstanceService>,
    pub authorization_id: Option<Uuid>,
}

#[derive(Clone)]
pub struct InstanceStore<C = DatabaseConnection> {
    db: C,
    w: Writes,
    authorizations: AuthorizationStore<C>,
}

impl<C: Conn> InstanceStore<C> {
    pub fn new(db: C, authorizations: AuthorizationStore<C>) -> Self {
        Self {
            db,
            authorizations,
            w: Writes::default(),
        }
    }

    pub(crate) fn with_writes(mut self, w: Writes) -> Self {
        self.w = w;
        self
    }

    pub async fn scope_of(&self, slug: &Slug) -> Result<Option<Scope>, StoreError> {
        Ok(self
            .row_by_slug(slug)
            .await?
            .map(|r| Scope::from_owner(r.owner_id)))
    }

    pub async fn get(&self, scope: Scope, slug: &Slug) -> Result<Option<Instance>, StoreError> {
        Ok(self.get_row(scope, slug).await?.map(|r| r.instance))
    }

    /// The instance with its references' ids and scopes (for `resolve`).
    pub async fn get_row(
        &self,
        scope: Scope,
        slug: &Slug,
    ) -> Result<Option<InstanceRow>, StoreError> {
        match self.row_by_slug(slug).await? {
            Some(row) if Scope::from_owner(row.owner_id) == scope => {
                Ok(Some(self.to_row(row).await?))
            }
            _ => Ok(None),
        }
    }

    pub async fn list(&self, scope: Scope) -> Result<Vec<Instance>, StoreError> {
        let rows = instances::Entity::find()
            .filter(in_scope(instances::Column::OwnerId, scope))
            .order_by_asc(instances::Column::Slug)
            .all(&self.db)
            .await
            .map_err(db_err("instance::list"))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(self.to_row(row).await?.instance);
        }
        Ok(out)
    }

    /// How many instances, in any scope, bind an authorization over the service `service_slug`.
    /// A count, not slugs: a space service may back other users' personal instances.
    pub async fn authorized_over_service(&self, service_slug: &Slug) -> Result<u64, StoreError> {
        let Some(service) = services::Entity::find()
            .filter(services::Column::Slug.eq(service_slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("instance::authorized_over_service"))?
        else {
            return Ok(0);
        };
        instances::Entity::find()
            .filter(instances::Column::ServiceId.eq(Some(service.id)))
            .filter(instances::Column::AuthorizationId.is_not_null())
            .count(&self.db)
            .await
            .map_err(db_err("instance::authorized_over_service"))
    }

    /// Creates an instance with the `none` authorization — exactly what `pack::import` (a public
    /// path) may create; binding a credential stays a signed-in human's job (I5).
    pub async fn create_without_authorization(
        &self,
        instance: &Instance,
    ) -> Result<(), StoreError> {
        if instance.authorization.is_some() {
            return Err(StoreError::Conflict(
                "an authorization is bound to an instance only through a signed-in session".into(),
            ));
        }
        self.create(instance).await
    }

    pub(crate) async fn create(&self, instance: &Instance) -> Result<(), StoreError> {
        if let Some(existing) = self.scope_of(&instance.slug).await? {
            if existing != instance.scope {
                return Err(slug_taken("instance", &instance.slug));
            }
            return Err(StoreError::Conflict(format!(
                "instance {:?} already exists",
                instance.slug.as_str()
            )));
        }
        super::pending_slug::ensure_not_pending(
            &self.db,
            instance.scope,
            super::pending_slug::Held::Object("instance"),
            "instance",
            &instance.slug,
        )
        .await?;
        let active = self.to_active_model(instance, Uuid::new_v4()).await?;
        let txn = self.db.begin().await.map_err(db_err("instance::create"))?;
        active
            .insert(&txn)
            .await
            .map_err(db_err("instance::create"))?;
        self.w.bump(&txn, instance.scope).await?;
        txn.commit().await.map_err(db_err("instance::create"))
    }

    pub(crate) async fn update(&self, instance: &Instance) -> Result<(), StoreError> {
        let id = self.id_by_slug(instance.scope, &instance.slug).await?;
        let mut active = self.to_active_model(instance, id).await?;
        active.updated_at = Set(Utc::now().into());
        let txn = self.db.begin().await.map_err(db_err("instance::update"))?;
        active
            .update(&txn)
            .await
            .map_err(db_err("instance::update"))?;
        self.w.bump(&txn, instance.scope).await?;
        txn.commit().await.map_err(db_err("instance::update"))
    }

    /// Refuses while an endpoint lists the instance or a script's manifest names it (the FKs are
    /// `RESTRICT`), naming the first user, so an endpoint never changes silently.
    pub(crate) async fn delete(&self, scope: Scope, slug: &Slug) -> Result<(), StoreError> {
        let id = self.id_by_slug(scope, slug).await?;
        if let Some(item) = endpoint_items::Entity::find()
            .filter(endpoint_items::Column::InstanceId.eq(id))
            .one(&self.db)
            .await
            .map_err(db_err("instance::delete"))?
            && let Some(ep) = endpoints::Entity::find_by_id(item.endpoint_id)
                .one(&self.db)
                .await
                .map_err(db_err("instance::delete"))?
        {
            return Err(StoreError::Conflict(format!(
                "instance {:?} is used by endpoint {:?}",
                slug.as_str(),
                ep.slug
            )));
        }
        if let Some(link) = script_instances::Entity::find()
            .filter(script_instances::Column::InstanceId.eq(id))
            .one(&self.db)
            .await
            .map_err(db_err("instance::delete"))?
            && let Some(script) = scripts::Entity::find_by_id(link.script_id)
                .one(&self.db)
                .await
                .map_err(db_err("instance::delete"))?
        {
            return Err(StoreError::Conflict(format!(
                "instance {:?} is used by script {:?}",
                slug.as_str(),
                script.slug
            )));
        }
        let txn = self.db.begin().await.map_err(db_err("instance::delete"))?;
        instances::Entity::delete_by_id(id)
            .exec(&txn)
            .await
            .map_err(super::in_use_err(
                "instance::delete",
                format!("instance {:?}", slug.as_str()),
            ))?;
        self.w.bump(&txn, scope).await?;
        txn.commit().await.map_err(db_err("instance::delete"))
    }

    pub(crate) async fn id_by_slug(&self, scope: Scope, slug: &Slug) -> Result<Uuid, StoreError> {
        match self.row_by_slug(slug).await? {
            Some(row) if Scope::from_owner(row.owner_id) == scope => Ok(row.id),
            _ => Err(StoreError::NotFound),
        }
    }

    pub(crate) async fn slug_by_id(&self, id: Uuid) -> Result<Slug, StoreError> {
        let row = instances::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(db_err("instance::slug_by_id"))?
            .ok_or(StoreError::NotFound)?;
        parse_slug(&row.slug)
    }

    async fn row_by_slug(&self, slug: &Slug) -> Result<Option<instances::Model>, StoreError> {
        instances::Entity::find()
            .filter(instances::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("instance::row_by_slug"))
    }

    async fn to_active_model(
        &self,
        instance: &Instance,
        id: Uuid,
    ) -> Result<instances::ActiveModel, StoreError> {
        let Some(service_slug) = &instance.service_slug else {
            return Err(StoreError::Conflict(format!(
                "instance {:?} needs a service",
                instance.slug.as_str()
            )));
        };
        let services = ServiceStore::new(self.db.clone());
        let service_scope = check_reference(
            Reference::InstanceService,
            instance.scope,
            services.scope_of(service_slug).await?,
        )?;
        let service_id = services.id_by_slug(service_scope, service_slug).await?;
        let authorization_id = match &instance.authorization {
            None => None,
            Some(slug) => {
                let target = check_reference(
                    Reference::InstanceAuthorization,
                    instance.scope,
                    self.authorizations.scope_of(slug).await?,
                )?;
                Some(self.authorizations.id_by_slug(target, slug).await?)
            }
        };
        Ok(instances::ActiveModel {
            id: Set(id),
            version_id: Set(self.w.version_id(instance.scope)?),
            scope_kind: Set(instance.scope.kind().as_db().to_owned()),
            owner_id: Set(instance.scope.owner_id()),
            slug: Set(instance.slug.as_str().to_owned()),
            service_id: Set(Some(service_id)),
            authorization_id: Set(authorization_id),
            scopes: Set(strings_to_json(&instance.scopes)),
            audience: Set(instance.audience.clone()),
            bound_origin: Set(instance.bound_origin.to_string()),
            ..Default::default()
        })
    }

    async fn to_row(&self, row: instances::Model) -> Result<InstanceRow, StoreError> {
        let service = match row.service_id {
            None => None,
            Some(id) => Some(
                services::Entity::find_by_id(id)
                    .one(&self.db)
                    .await
                    .map_err(db_err("instance::to_row"))?
                    .ok_or_else(|| StoreError::Malformed("instances: dangling service".into()))?,
            ),
        };
        let authorization = match row.authorization_id {
            None => None,
            Some(id) => Some(
                authorizations::Entity::find_by_id(id)
                    .one(&self.db)
                    .await
                    .map_err(db_err("instance::to_row"))?
                    .ok_or_else(|| {
                        StoreError::Malformed("instances: dangling authorization".into())
                    })?,
            ),
        };
        Ok(InstanceRow {
            service: service.as_ref().map(|s| InstanceService {
                id: s.id,
                scope: Scope::from_owner(s.owner_id),
            }),
            authorization_id: row.authorization_id,
            instance: Instance {
                scope: Scope::from_owner(row.owner_id),
                slug: parse_slug(&row.slug)?,
                service_slug: service.map(|s| parse_slug(&s.slug)).transpose()?,
                authorization: authorization.map(|a| parse_slug(&a.slug)).transpose()?,
                scopes: json_string_array(&row.scopes, "instances.scopes")?,
                audience: row.audience,
                bound_origin: parse_origin(&row.bound_origin)?,
            },
        })
    }
}
