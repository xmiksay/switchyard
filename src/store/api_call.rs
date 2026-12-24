//! `api_calls` façade. [`ApiCallStore::get`] does the composite read in one pass — the
//! api_call row, its params (ordered by `position`, I7), its service slug, and its tags —
//! because MCP, the CLI, the admin API and pack export all need exactly this shape; giving it
//! one home here means the join is written once. An api_call names no auth provider of its
//! own — an instance binds a service to an authorization, and every api_call of the service is a
//! method of that instance; see `resolve::instance_bind`.
//!
//! `projection`/`pagination` are JSONB; decoding them into
//! [`crate::model::Projection`]/[`crate::model::Pagination`] (and reporting a malformed
//! shape as [`StoreError::Malformed`]) is this module's job, not a caller's.

use std::collections::BTreeSet;
use std::str::FromStr;

use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, Set,
};
use uuid::Uuid;

use crate::entity::api_calls;
use crate::model::{ApiCall, Scope, Slug, Tag};

use super::api_call_params::{load_params, replace_params};
use super::api_call_projection::{
    json_to_pagination, json_to_projection, pagination_to_json, projection_to_json,
};
use super::conn::{Conn, Writes};
use super::{
    ServiceStore, StoreError, TagStore, access_to_str, db_err, in_scope, json_string_map,
    parse_slug, slug_taken, str_to_access, string_map_to_json,
};

/// An api_call plus the tags it carries. Tags aren't a field of [`ApiCall`] itself (tag
/// membership is a join, not part of an api_call's own definition, and tags are only labels) —
/// this pairing exists for the views that show both (the API's and the MCP control plane's
/// api_call list/get) and for `server::api::validate_write`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggedApiCall {
    pub api_call: ApiCall,
    pub tags: BTreeSet<Tag>,
}

#[derive(Clone)]
pub struct ApiCallStore<C = DatabaseConnection> {
    db: C,
    w: Writes,
}

impl<C: Conn> ApiCallStore<C> {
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
        Ok(api_calls::Entity::find()
            .filter(api_calls::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("api_calls::scope_of"))?
            .map(|row| Scope::from_owner(row.owner_id)))
    }

    pub async fn get(
        &self,
        scope: Scope,
        service_slug: &Slug,
        slug: &Slug,
    ) -> Result<Option<TaggedApiCall>, StoreError> {
        let service_id = match self.services().id_by_slug(scope, service_slug).await {
            Ok(id) => id,
            Err(StoreError::NotFound) => return Ok(None),
            Err(e) => return Err(e),
        };
        let Some(row) = api_calls::Entity::find()
            .filter(in_scope(api_calls::Column::OwnerId, scope))
            .filter(api_calls::Column::ServiceId.eq(service_id))
            .filter(api_calls::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("api_call::get"))?
        else {
            return Ok(None);
        };
        self.assemble(row, service_slug.clone()).await.map(Some)
    }

    /// Every api_call `scope` owns, for `resolve::build_plan`'s enumeration. Not paginated:
    /// the definition set is operator-curated, not user-generated data.
    pub async fn list_all(&self, scope: Scope) -> Result<Vec<TaggedApiCall>, StoreError> {
        let rows = api_calls::Entity::find()
            .filter(in_scope(api_calls::Column::OwnerId, scope))
            .order_by_asc(api_calls::Column::Slug)
            .all(&self.db)
            .await
            .map_err(db_err("api_call::list_all"))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let service_slug = self.services().slug_by_id(row.service_id).await?;
            out.push(self.assemble(row, service_slug).await?);
        }
        Ok(out)
    }

    /// Every api_call on the service with row id `service_id` — the methods of an instance over
    /// it, whatever scope the caller resolves the instance in.
    pub async fn list_for_service(&self, service_id: Uuid) -> Result<Vec<ApiCall>, StoreError> {
        let rows = api_calls::Entity::find()
            .filter(api_calls::Column::ServiceId.eq(service_id))
            .order_by_asc(api_calls::Column::Slug)
            .all(&self.db)
            .await
            .map_err(db_err("api_call::list_for_service"))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let service_slug = self.services().slug_by_id(row.service_id).await?;
            out.push(self.assemble(row, service_slug).await?.api_call);
        }
        Ok(out)
    }

    pub async fn create(&self, api_call: &ApiCall, tags: &BTreeSet<Tag>) -> Result<(), StoreError> {
        if let Some(existing) = self.scope_of(&api_call.slug).await? {
            if existing != api_call.scope {
                return Err(slug_taken("api_call", &api_call.slug));
            }
            return Err(StoreError::Conflict(format!(
                "api_call {:?} already exists on service {:?}",
                api_call.slug.as_str(),
                api_call.service_slug.as_str()
            )));
        }
        super::pending_slug::ensure_not_pending(
            &self.db,
            api_call.scope,
            super::pending_slug::Held::ApiCall,
            "api_call",
            &api_call.slug,
        )
        .await?;
        let service_id = self
            .services()
            .id_by_slug(api_call.scope, &api_call.service_slug)
            .await?;
        let id = Uuid::new_v4();
        let txn = self.db.begin().await.map_err(db_err("api_call::create"))?;
        to_active_model(api_call, id, service_id, self.w.version_id(api_call.scope)?)
            .insert(&txn)
            .await
            .map_err(db_err("api_call::create"))?;
        replace_params(&txn, id, &api_call.params).await?;
        TagStore::new(self.db.clone())
            .set_api_call_tags(&txn, id, tags)
            .await?;
        self.w.bump(&txn).await?;
        txn.commit().await.map_err(db_err("api_call::create"))
    }

    pub async fn update(&self, api_call: &ApiCall, tags: &BTreeSet<Tag>) -> Result<(), StoreError> {
        let id = self
            .id_by_slug(api_call.scope, &api_call.service_slug, &api_call.slug)
            .await?;
        let service_id = self
            .services()
            .id_by_slug(api_call.scope, &api_call.service_slug)
            .await?;
        let txn = self.db.begin().await.map_err(db_err("api_call::update"))?;
        to_active_model(api_call, id, service_id, self.w.version_id(api_call.scope)?)
            .update(&txn)
            .await
            .map_err(db_err("api_call::update"))?;
        replace_params(&txn, id, &api_call.params).await?;
        TagStore::new(self.db.clone())
            .set_api_call_tags(&txn, id, tags)
            .await?;
        self.w.bump(&txn).await?;
        txn.commit().await.map_err(db_err("api_call::update"))
    }

    pub async fn delete(
        &self,
        scope: Scope,
        service_slug: &Slug,
        slug: &Slug,
    ) -> Result<(), StoreError> {
        let id = self.id_by_slug(scope, service_slug, slug).await?;
        let txn = self.db.begin().await.map_err(db_err("api_call::delete"))?;
        api_calls::Entity::delete_by_id(id)
            .exec(&txn)
            .await
            .map_err(db_err("api_call::delete"))?;
        self.w.bump(&txn).await?;
        txn.commit().await.map_err(db_err("api_call::delete"))
    }

    pub(crate) async fn id_by_slug(
        &self,
        scope: Scope,
        service_slug: &Slug,
        slug: &Slug,
    ) -> Result<Uuid, StoreError> {
        let service_id = self.services().id_by_slug(scope, service_slug).await?;
        api_calls::Entity::find()
            .filter(in_scope(api_calls::Column::OwnerId, scope))
            .filter(api_calls::Column::ServiceId.eq(service_id))
            .filter(api_calls::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("api_call::id_by_slug"))?
            .map(|r| r.id)
            .ok_or(StoreError::NotFound)
    }

    /// The api_call `slug` on the service with row id `service_id` — a method of an instance
    /// over that service (an endpoint alias names one this way).
    pub(crate) async fn id_on_service(
        &self,
        service_id: Uuid,
        slug: &Slug,
    ) -> Result<Uuid, StoreError> {
        api_calls::Entity::find()
            .filter(api_calls::Column::ServiceId.eq(service_id))
            .filter(api_calls::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("api_call::id_on_service"))?
            .map(|r| r.id)
            .ok_or(StoreError::NotFound)
    }

    /// An api_call's slug from its primary key (an alias row's `api_call_id`).
    pub(crate) async fn slug_by_id(&self, id: Uuid) -> Result<Slug, StoreError> {
        let row = api_calls::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(db_err("api_call::slug_by_id"))?
            .ok_or(StoreError::NotFound)?;
        parse_slug(&row.slug)
    }

    async fn assemble(
        &self,
        row: api_calls::Model,
        service_slug: Slug,
    ) -> Result<TaggedApiCall, StoreError> {
        let id = row.id;
        let params = load_params(&self.db, id).await?;
        let tags = TagStore::new(self.db.clone()).tags_for_api_call(id).await?;
        let api_call = to_model(row, service_slug, params)?;
        Ok(TaggedApiCall { api_call, tags })
    }

    fn services(&self) -> ServiceStore<C> {
        ServiceStore::new(self.db.clone())
    }
}

fn to_active_model(
    api_call: &ApiCall,
    id: Uuid,
    service_id: Uuid,
    version_id: Option<Uuid>,
) -> api_calls::ActiveModel {
    api_calls::ActiveModel {
        id: Set(id),
        version_id: Set(version_id),
        scope_kind: Set(api_call.scope.kind().as_db().to_owned()),
        owner_id: Set(api_call.scope.owner_id()),
        service_id: Set(service_id),
        slug: Set(api_call.slug.as_str().to_owned()),
        method: Set(api_call.method.to_string()),
        path_template: Set(api_call.path_template.clone()),
        query_fixed: Set(string_map_to_json(&api_call.query_fixed)),
        body_template: Set(api_call.body_template.clone()),
        access: Set(access_to_str(api_call.access).to_owned()),
        idempotent: Set(api_call.idempotent),
        projection: Set(api_call.projection.as_ref().map(projection_to_json)),
        pagination: Set(pagination_to_json(&api_call.pagination)),
        timeout_ms: Set(api_call.timeout_ms.map(|v| v as i32)),
        max_response_bytes: Set(api_call.max_response_bytes.map(|v| v as i64)),
        description: Set(api_call.description.clone().unwrap_or_default()),
        ..Default::default()
    }
}

fn to_model(
    row: api_calls::Model,
    service_slug: Slug,
    params: Vec<crate::model::Param>,
) -> Result<ApiCall, StoreError> {
    let access = str_to_access(&row.access)?;
    let method = http::Method::from_str(&row.method)
        .map_err(|e| StoreError::Malformed(format!("api_calls.method {:?}: {e}", row.method)))?;
    let projection = row
        .projection
        .as_ref()
        .map(json_to_projection)
        .transpose()?;
    let pagination = json_to_pagination(row.pagination.as_ref())?;

    Ok(ApiCall {
        scope: Scope::from_owner(row.owner_id),
        slug: parse_slug(&row.slug)?,
        service_slug,
        method,
        path_template: row.path_template,
        query_fixed: json_string_map(&row.query_fixed, "api_calls.query_fixed")?,
        body_template: row.body_template,
        access,
        idempotent: row.idempotent,
        projection,
        pagination,
        timeout_ms: row.timeout_ms.map(|v| v as u32),
        max_response_bytes: row.max_response_bytes.map(|v| v as u64),
        params,
        // `''` and "no description" are the same thing to a schema consumer (see
        // `api_call_params`'s identical collapse) — carrying a third (empty-string) state
        // through `model::ApiCall::description` would just push the check onto every reader.
        description: (!row.description.is_empty()).then_some(row.description),
    })
}
