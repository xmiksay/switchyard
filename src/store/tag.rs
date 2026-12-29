//! `tags` + `object_tags` façade (issue #53): the global tag store and which tags an object
//! carries. Neither is versioned or stamped with a version, and neither bumps the definition
//! generation — tags change no plan. Who may write either is `authz::tags`'s call, made by the
//! API before it reaches here.

use std::collections::{BTreeMap, BTreeSet};

use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter,
    QueryOrder, QuerySelect, Set,
};
use uuid::Uuid;

use crate::entity::{object_tags, tags};
use crate::model::{Slug, TagColor, TagDef, TagKind};

use super::conn::Conn;
use super::spec_rows::stmt;
use super::{StoreError, db_err, parse_slug};

/// First key of [`TagStore::assign`]'s advisory lock; the second is `hashtext(kind:key)`.
const ASSIGN_LOCK_CLASS: i32 = 0x5359_5447; // "SYTG"

/// The taggable kinds that are versioned definitions (a space object may exist only as a
/// draft), with their live table. Their versions' `kind` is the tag kind, except an api_call,
/// which lives inside its service's version.
const DEFINITION_TABLES: &[(TagKind, &str)] = &[
    (TagKind::Service, "services"),
    (TagKind::ApiCall, "api_calls"),
    (TagKind::Instance, "instances"),
    (TagKind::Authorization, "authorizations"),
    (TagKind::ExternalApp, "external_apps"),
    (TagKind::Script, "scripts"),
    (TagKind::Command, "commands"),
    (TagKind::Agent, "agents"),
    (TagKind::Skill, "skills"),
    (TagKind::Endpoint, "endpoints"),
];

#[derive(Clone)]
pub struct TagStore<C = DatabaseConnection> {
    db: C,
}

impl<C: Conn> TagStore<C> {
    pub fn new(db: C) -> Self {
        Self { db }
    }

    /// Every tag of the store, by slug.
    pub async fn list(&self) -> Result<Vec<TagDef>, StoreError> {
        tags::Entity::find()
            .order_by_asc(tags::Column::Slug)
            .all(&self.db)
            .await
            .map_err(db_err("tag::list"))?
            .into_iter()
            .map(to_model)
            .collect()
    }

    pub async fn get(&self, slug: &Slug) -> Result<Option<TagDef>, StoreError> {
        self.row(slug).await?.map(to_model).transpose()
    }

    pub async fn create(&self, tag: &TagDef) -> Result<(), StoreError> {
        tags::ActiveModel {
            id: Set(Uuid::new_v4()),
            slug: Set(tag.slug.as_str().to_owned()),
            name: Set(tag.name.clone()),
            description: Set(tag.description.clone()),
            color: Set(tag.color.as_ref().map(|c| c.as_str().to_owned())),
            ..Default::default()
        }
        .insert(&self.db)
        .await
        .map_err(|e| match e.sql_err() {
            Some(sea_orm::SqlErr::UniqueConstraintViolation(_)) => {
                StoreError::Conflict(format!("tag {:?} already exists", tag.slug.as_str()))
            }
            _ => db_err("tag::create")(e),
        })?;
        Ok(())
    }

    /// Changes a tag's name, description and colour; its slug stays.
    pub async fn update(&self, tag: &TagDef) -> Result<(), StoreError> {
        let row = self.row(&tag.slug).await?.ok_or(StoreError::NotFound)?;
        tags::ActiveModel {
            id: Set(row.id),
            name: Set(tag.name.clone()),
            description: Set(tag.description.clone()),
            color: Set(tag.color.as_ref().map(|c| c.as_str().to_owned())),
            updated_at: Set(chrono::Utc::now().into()),
            ..Default::default()
        }
        .update(&self.db)
        .await
        .map_err(db_err("tag::update"))?;
        Ok(())
    }

    /// Deletes a tag; its assignments go with it (`ON DELETE CASCADE`) — nothing is blocked.
    pub async fn delete(&self, slug: &Slug) -> Result<(), StoreError> {
        let res = tags::Entity::delete_many()
            .filter(tags::Column::Slug.eq(slug.as_str()))
            .exec(&self.db)
            .await
            .map_err(db_err("tag::delete"))?;
        if res.rows_affected == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    /// The tag slugs of every object of `kind` that carries any: object key → slugs (sorted).
    /// The caller shows only the rows it already lists, so nothing here leaks an object.
    pub async fn of_kind(
        &self,
        kind: TagKind,
    ) -> Result<BTreeMap<String, Vec<String>>, StoreError> {
        let rows = self
            .db
            .query_all(stmt(
                "SELECT o.object_key, t.slug FROM object_tags o JOIN tags t ON t.id = o.tag_id \
                 WHERE o.kind = $1 ORDER BY o.object_key, t.slug",
                vec![kind.as_str().into()],
            ))
            .await
            .map_err(db_err("tag::of_kind"))?;
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for r in rows {
            let key: String = r
                .try_get("", "object_key")
                .map_err(db_err("tag::of_kind"))?;
            let slug: String = r.try_get("", "slug").map_err(db_err("tag::of_kind"))?;
            out.entry(key).or_default().push(slug);
        }
        Ok(out)
    }

    /// The tag slugs one object carries (sorted).
    pub async fn of_object(&self, kind: TagKind, key: &str) -> Result<Vec<String>, StoreError> {
        of_object_on(&self.db, kind, key).await
    }

    /// Replaces the tags `(kind, key)` carries with `wanted`, **silently dropping** every slug
    /// the store does not hold (issue #53: a loose binding, never an error). Returns what it
    /// now carries. Two saves of one object serialize on a transaction-level advisory lock on
    /// `(kind, key)` (the later one wins whole), and the insert ignores a row already there, so a
    /// concurrent assign never fails on the primary key. The kept tags are share-locked so a
    /// concurrent delete cannot slip between the lookup and the insert.
    pub async fn assign(
        &self,
        kind: TagKind,
        key: &str,
        wanted: &BTreeSet<String>,
    ) -> Result<Vec<String>, StoreError> {
        let ctx = "tag::assign";
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        txn.execute(stmt(
            "SELECT pg_advisory_xact_lock($1, hashtext($2))",
            vec![ASSIGN_LOCK_CLASS.into(), format!("{kind}:{key}").into()],
        ))
        .await
        .map_err(db_err(ctx))?;
        object_tags::Entity::delete_many()
            .filter(object_tags::Column::Kind.eq(kind.as_str()))
            .filter(object_tags::Column::ObjectKey.eq(key))
            .exec(&txn)
            .await
            .map_err(db_err(ctx))?;
        let known = if wanted.is_empty() {
            Vec::new()
        } else {
            tags::Entity::find()
                .filter(tags::Column::Slug.is_in(wanted.iter().cloned()))
                .lock_shared()
                .all(&txn)
                .await
                .map_err(db_err(ctx))?
        };
        for t in &known {
            txn.execute(stmt(
                "INSERT INTO object_tags (kind, object_key, tag_id) VALUES ($1, $2, $3) \
                 ON CONFLICT DO NOTHING",
                vec![kind.as_str().into(), key.into(), t.id.into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        }
        let now = of_object_on(&txn, kind, key).await?;
        txn.commit().await.map_err(db_err(ctx))?;
        Ok(now)
    }

    /// Forgets the tags of every definition that is neither a live row nor a pending version
    /// (issue #53): a draft-only space object — tagged right after its create — whose draft was
    /// withdrawn, discarded or rejected, and an api_call no pending service holds any more.
    /// Without this a later object of the same slug, even someone's personal one, would inherit
    /// them. Run by every draft write and decision, after its versions are written; an approved
    /// object (its live row) and a pending one keep theirs.
    pub async fn forget_unbacked(&self) -> Result<u64, StoreError> {
        let mut gone = 0;
        for (kind, table) in DEFINITION_TABLES {
            let pending = if *kind == TagKind::ApiCall {
                "SELECT 1 FROM versions v WHERE v.status = 'pending' AND v.kind = 'service' \
                 AND v.content -> 'api_calls' ? o.object_key"
            } else {
                "SELECT 1 FROM versions v WHERE v.status = 'pending' AND v.kind = o.kind \
                 AND v.slug = o.object_key"
            };
            let res = self
                .db
                .execute(stmt(
                    &format!(
                        "DELETE FROM object_tags o WHERE o.kind = $1 \
                         AND NOT EXISTS (SELECT 1 FROM {table} t WHERE t.slug = o.object_key) \
                         AND NOT EXISTS ({pending})"
                    ),
                    vec![kind.as_str().into()],
                ))
                .await
                .map_err(db_err("tag::forget_unbacked"))?;
            gone += res.rows_affected();
        }
        Ok(gone)
    }

    async fn row(&self, slug: &Slug) -> Result<Option<tags::Model>, StoreError> {
        tags::Entity::find()
            .filter(tags::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("tag::get"))
    }
}

async fn of_object_on<K: ConnectionTrait>(
    conn: &K,
    kind: TagKind,
    key: &str,
) -> Result<Vec<String>, StoreError> {
    let rows = conn
        .query_all(stmt(
            "SELECT t.slug FROM object_tags o JOIN tags t ON t.id = o.tag_id \
             WHERE o.kind = $1 AND o.object_key = $2 ORDER BY t.slug",
            vec![kind.as_str().into(), key.into()],
        ))
        .await
        .map_err(db_err("tag::of_object"))?;
    rows.iter()
        .map(|r| r.try_get("", "slug").map_err(db_err("tag::of_object")))
        .collect()
}

fn to_model(row: tags::Model) -> Result<TagDef, StoreError> {
    Ok(TagDef {
        slug: parse_slug(&row.slug)?,
        name: row.name,
        description: row.description,
        color: row
            .color
            .map(|c| c.parse::<TagColor>())
            .transpose()
            .map_err(|e| StoreError::Malformed(e.to_string()))?,
    })
}
