//! `scope_vars` façade (roadmap Fáze 12): a scope's secret variables. `value` is sealed with the
//! [`SecretBackend`] under AAD `scope_vars\0value\0<id>` and opened only by [`VarStore::values`]
//! — for a run's process, never for a view. Not versioned: a write counts at once.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, Set,
};
use uuid::Uuid;

use crate::entity::scope_vars;
use crate::model::{Scope, ScopeVar};
use crate::secret::{Aad, Sealed, Secret, SecretBackend};

use super::{StoreError, db_err, in_scope};

fn aad(id: Uuid) -> Aad<'static> {
    Aad {
        table: "scope_vars",
        column: "value",
        row_id: id,
    }
}

#[derive(Clone)]
pub struct VarStore {
    db: DatabaseConnection,
    secrets: Arc<dyn SecretBackend>,
}

impl VarStore {
    pub fn new(db: DatabaseConnection, secrets: Arc<dyn SecretBackend>) -> Self {
        Self { db, secrets }
    }

    /// Every variable of `scope`, by name — metadata only.
    pub async fn list(&self, scope: Scope) -> Result<Vec<ScopeVar>, StoreError> {
        Ok(scope_vars::Entity::find()
            .filter(in_scope(scope_vars::Column::OwnerId, scope))
            .order_by_asc(scope_vars::Column::Name)
            .all(&self.db)
            .await
            .map_err(db_err("var::list"))?
            .into_iter()
            .map(to_model)
            .collect())
    }

    async fn row(&self, scope: Scope, name: &str) -> Result<Option<scope_vars::Model>, StoreError> {
        scope_vars::Entity::find()
            .filter(in_scope(scope_vars::Column::OwnerId, scope))
            .filter(scope_vars::Column::Name.eq(name))
            .one(&self.db)
            .await
            .map_err(db_err("var::row"))
    }

    /// Sets (creates or replaces) `name` of `scope`. The caller checked the name and value
    /// (`model::var`).
    pub async fn set(
        &self,
        scope: Scope,
        name: &str,
        value: &Secret,
        by: Option<Uuid>,
    ) -> Result<ScopeVar, StoreError> {
        let row = match self.row(scope, name).await? {
            Some(existing) => {
                let id = existing.id;
                let mut active: scope_vars::ActiveModel = existing.into();
                active.value = Set(self.seal(id, value).await?);
                active.updated_by = Set(by);
                active.updated_at = Set(Utc::now().into());
                active.update(&self.db).await.map_err(db_err("var::set"))?
            }
            None => {
                let id = Uuid::new_v4();
                scope_vars::ActiveModel {
                    id: Set(id),
                    scope_kind: Set(scope.kind().as_db().to_owned()),
                    owner_id: Set(scope.owner_id()),
                    name: Set(name.to_owned()),
                    value: Set(self.seal(id, value).await?),
                    updated_by: Set(by),
                    ..Default::default()
                }
                .insert(&self.db)
                .await
                .map_err(|e| match e.sql_err() {
                    Some(sea_orm::SqlErr::UniqueConstraintViolation(_)) => StoreError::Conflict(
                        format!("variable {name:?} was just created by someone else; try again"),
                    ),
                    _ => db_err("var::set")(e),
                })?
            }
        };
        Ok(to_model(row))
    }

    /// Deletes `name` of `scope`; `false` when there was none.
    pub async fn delete(&self, scope: Scope, name: &str) -> Result<bool, StoreError> {
        let done = scope_vars::Entity::delete_many()
            .filter(in_scope(scope_vars::Column::OwnerId, scope))
            .filter(scope_vars::Column::Name.eq(name))
            .exec(&self.db)
            .await
            .map_err(db_err("var::delete"))?;
        Ok(done.rows_affected > 0)
    }

    /// The opened values of `names` in `scope` — what a run's process receives. A name with no
    /// variable is simply absent (the caller refuses the run, `missing_var`).
    pub async fn values(
        &self,
        scope: Scope,
        names: &BTreeSet<String>,
    ) -> Result<BTreeMap<String, Secret>, StoreError> {
        if names.is_empty() {
            return Ok(BTreeMap::new());
        }
        let rows = scope_vars::Entity::find()
            .filter(in_scope(scope_vars::Column::OwnerId, scope))
            .filter(scope_vars::Column::Name.is_in(names.iter().cloned()))
            .all(&self.db)
            .await
            .map_err(db_err("var::values"))?;
        let mut out = BTreeMap::new();
        for row in rows {
            let sealed: Sealed = serde_json::from_value(row.value)
                .map_err(|e| StoreError::Malformed(format!("scope_vars.value: {e}")))?;
            let value = self
                .secrets
                .open(&aad(row.id), &sealed)
                .await
                .map_err(|e| StoreError::Malformed(format!("scope_vars.value: {e}")))?;
            out.insert(row.name, value);
        }
        Ok(out)
    }

    async fn seal(&self, id: Uuid, value: &Secret) -> Result<serde_json::Value, StoreError> {
        let sealed = self
            .secrets
            .seal(&aad(id), value)
            .await
            .map_err(|e| StoreError::Internal(format!("sealing a variable: {e}")))?;
        serde_json::to_value(sealed)
            .map_err(|e| StoreError::Internal(format!("encoding a sealed variable: {e}")))
    }
}

fn to_model(row: scope_vars::Model) -> ScopeVar {
    ScopeVar {
        scope: Scope::from_owner(row.owner_id),
        name: row.name,
        created_at: row.created_at.with_timezone(&Utc),
        updated_at: row.updated_at.with_timezone(&Utc),
        updated_by: row.updated_by,
    }
}
