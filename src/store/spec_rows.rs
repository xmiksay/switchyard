//! The rows of a `spec` table (`skills`, `agents`; roadmap Fáze 7) — a scope, a slug, the version
//! a space row came from and the whole definition as JSON. Raw SQL so one helper serves both.

use sea_orm::{ConnectionTrait, DbBackend, QueryResult, Statement};
use serde_json::Value;
use uuid::Uuid;

use crate::model::{Scope, Slug};

use super::conn::{Conn, Writes};
use super::{StoreError, db_err, parse_slug, slug_taken};

pub(super) fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}

fn scope_of_row(r: &QueryResult, ctx: &'static str) -> Result<Scope, StoreError> {
    let owner: Option<Uuid> = r.try_get("", "owner_id").map_err(db_err(ctx))?;
    Ok(Scope::from_owner(owner))
}

/// One `spec` table (`skills` or `agents`).
#[derive(Clone)]
pub(super) struct Rows<C> {
    pub(super) db: C,
    pub(super) table: &'static str,
    pub(super) kind: &'static str,
}

impl<C: Conn> Rows<C> {
    pub(super) async fn scope_of(&self, slug: &Slug) -> Result<Option<Scope>, StoreError> {
        let ctx = "spec::scope_of";
        let row = self
            .db
            .query_one(stmt(
                &format!("SELECT owner_id FROM {} WHERE slug = $1", self.table),
                vec![slug.as_str().into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        row.map(|r| scope_of_row(&r, ctx)).transpose()
    }

    pub(super) async fn get(
        &self,
        scope: Scope,
        slug: &Slug,
    ) -> Result<Option<(Uuid, Value)>, StoreError> {
        let ctx = "spec::get";
        let row = self
            .db
            .query_one(stmt(
                &format!(
                    "SELECT id, spec FROM {} WHERE slug = $1 AND owner_id IS NOT DISTINCT FROM $2",
                    self.table
                ),
                vec![slug.as_str().into(), scope.owner_id().into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        row.map(|r| -> Result<(Uuid, Value), StoreError> {
            Ok((
                r.try_get("", "id").map_err(db_err(ctx))?,
                r.try_get("", "spec").map_err(db_err(ctx))?,
            ))
        })
        .transpose()
    }

    pub(super) async fn list(&self, scope: Scope) -> Result<Vec<(Slug, Value)>, StoreError> {
        let ctx = "spec::list";
        let rows = self
            .db
            .query_all(stmt(
                &format!(
                    "SELECT slug, spec FROM {} WHERE owner_id IS NOT DISTINCT FROM $1 ORDER BY slug",
                    self.table
                ),
                vec![scope.owner_id().into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        rows.iter()
            .map(|r| {
                let slug: String = r.try_get("", "slug").map_err(db_err(ctx))?;
                Ok((
                    parse_slug(&slug)?,
                    r.try_get("", "spec").map_err(db_err(ctx))?,
                ))
            })
            .collect()
    }

    pub(super) async fn slug_by_id(&self, id: Uuid) -> Result<Slug, StoreError> {
        let ctx = "spec::slug_by_id";
        let row = self
            .db
            .query_one(stmt(
                &format!("SELECT slug FROM {} WHERE id = $1", self.table),
                vec![id.into()],
            ))
            .await
            .map_err(db_err(ctx))?
            .ok_or(StoreError::NotFound)?;
        let slug: String = row.try_get("", "slug").map_err(db_err(ctx))?;
        parse_slug(&slug)
    }

    /// Inserts or updates the row inside `txn`; returns its id.
    pub(super) async fn write<K: ConnectionTrait>(
        &self,
        conn: &K,
        w: &Writes,
        scope: Scope,
        slug: &Slug,
        spec: Value,
        create: bool,
    ) -> Result<Uuid, StoreError> {
        let ctx = "spec::write";
        let version = w.version_id(scope)?;
        if create {
            if let Some(existing) = self.scope_of(slug).await? {
                return Err(if existing != scope {
                    slug_taken(self.kind, slug)
                } else {
                    StoreError::Conflict(format!(
                        "{} {:?} already exists",
                        self.kind,
                        slug.as_str()
                    ))
                });
            }
            super::pending_slug::ensure_not_pending(
                &self.db,
                scope,
                super::pending_slug::Held::Object(self.kind),
                self.kind,
                slug,
            )
            .await?;
            let id = Uuid::new_v4();
            conn.execute(stmt(
                &format!(
                    "INSERT INTO {} (id, scope_kind, owner_id, slug, version_id, spec) \
                     VALUES ($1, $2, $3, $4, $5, $6)",
                    self.table
                ),
                vec![
                    id.into(),
                    scope.kind().as_db().into(),
                    scope.owner_id().into(),
                    slug.as_str().into(),
                    version.into(),
                    spec.into(),
                ],
            ))
            .await
            .map_err(db_err(ctx))?;
            return Ok(id);
        }
        let (id, _) = self.get(scope, slug).await?.ok_or(StoreError::NotFound)?;
        conn.execute(stmt(
            &format!(
                "UPDATE {} SET spec = $2, version_id = $3, updated_at = now() WHERE id = $1",
                self.table
            ),
            vec![id.into(), spec.into(), version.into()],
        ))
        .await
        .map_err(db_err(ctx))?;
        Ok(id)
    }

    pub(super) async fn delete(
        &self,
        w: &Writes,
        scope: Scope,
        slug: &Slug,
    ) -> Result<(), StoreError> {
        let (id, _) = self.get(scope, slug).await?.ok_or(StoreError::NotFound)?;
        let txn = self.db.begin().await.map_err(db_err("spec::delete"))?;
        txn.execute(stmt(
            &format!("DELETE FROM {} WHERE id = $1", self.table),
            vec![id.into()],
        ))
        .await
        .map_err(super::in_use_err(
            "spec::delete",
            format!("{} {:?}", self.kind, slug.as_str()),
        ))?;
        w.bump(&txn).await?;
        txn.commit().await.map_err(db_err("spec::delete"))
    }
}
