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
use crate::model::{ObjectKey, ObjectKind, Slug, TagColor, TagDef, TagKind};

use super::conn::Conn;
use super::spec_rows::stmt;
use super::tag_backing;
use super::{StoreError, db_err, parse_slug};

/// First key of [`TagStore::assign`]'s advisory lock; the second is `hashtext(kind:key)`.
const ASSIGN_LOCK_CLASS: i32 = 0x5359_5447; // "SYTG"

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

    /// Changes a tag's name, description and colour (its slug stays) to what `merge` makes of
    /// the stored tag, under the row's lock in one transaction: two concurrent partial updates
    /// never lose each other's fields. `Ok(Err(_))`: `merge` refused, nothing changed.
    pub async fn update_with<E>(
        &self,
        slug: &Slug,
        merge: impl FnOnce(TagDef) -> Result<TagDef, E>,
    ) -> Result<Result<TagDef, E>, StoreError> {
        let ctx = "tag::update";
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        let row = tags::Entity::find()
            .filter(tags::Column::Slug.eq(slug.as_str()))
            .lock_exclusive()
            .one(&txn)
            .await
            .map_err(db_err(ctx))?
            .ok_or(StoreError::NotFound)?;
        let id = row.id;
        let tag = match merge(to_model(row)?) {
            Ok(tag) => tag,
            Err(e) => return Ok(Err(e)),
        };
        tags::ActiveModel {
            id: Set(id),
            name: Set(tag.name.clone()),
            description: Set(tag.description.clone()),
            color: Set(tag.color.as_ref().map(|c| c.as_str().to_owned())),
            updated_at: Set(chrono::Utc::now().into()),
            ..Default::default()
        }
        .update(&txn)
        .await
        .map_err(db_err(ctx))?;
        txn.commit().await.map_err(db_err(ctx))?;
        Ok(Ok(tag))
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

    /// The tag slugs of the objects `keys` of `kind` that carry any: object key → slugs
    /// (sorted). The caller passes only the rows it already lists, so nothing here leaks an
    /// object, and a list reads no other object's tags.
    pub async fn of_keys(
        &self,
        kind: TagKind,
        keys: Vec<String>,
    ) -> Result<BTreeMap<String, Vec<String>>, StoreError> {
        let ctx = "tag::of_keys";
        if keys.is_empty() {
            return Ok(BTreeMap::new());
        }
        let rows = self
            .db
            .query_all(stmt(
                "SELECT o.object_key, t.slug FROM object_tags o JOIN tags t ON t.id = o.tag_id \
                 WHERE o.kind = $1 AND o.object_key = ANY($2::text[]) \
                 ORDER BY o.object_key, t.slug",
                vec![kind.as_str().into(), keys.into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for r in rows {
            let key: String = r.try_get("", "object_key").map_err(db_err(ctx))?;
            let slug: String = r.try_get("", "slug").map_err(db_err(ctx))?;
            out.entry(key).or_default().push(slug);
        }
        Ok(out)
    }

    /// The keys of every object of `kind` carrying any of `slugs` (`all`: every one of them) —
    /// issue #64's tag filter. It reads across scopes: the caller intersects it with the rows it
    /// may see, so a key here never reaches a response on its own.
    pub async fn keys_tagged(
        &self,
        kind: TagKind,
        slugs: &BTreeSet<String>,
        all: bool,
    ) -> Result<BTreeSet<String>, StoreError> {
        let ctx = "tag::keys_tagged";
        if slugs.is_empty() {
            return Ok(BTreeSet::new());
        }
        let need = if all { slugs.len() as i64 } else { 1 };
        let rows = self
            .db
            .query_all(stmt(
                "SELECT o.object_key FROM object_tags o JOIN tags t ON t.id = o.tag_id \
                 WHERE o.kind = $1 AND t.slug = ANY($2::text[]) \
                 GROUP BY o.object_key HAVING count(DISTINCT t.slug) >= $3",
                vec![
                    kind.as_str().into(),
                    slugs.iter().cloned().collect::<Vec<_>>().into(),
                    need.into(),
                ],
            ))
            .await
            .map_err(db_err(ctx))?;
        rows.iter()
            .map(|r| r.try_get("", "object_key").map_err(db_err(ctx)))
            .collect()
    }

    /// The tag slugs one object carries (sorted).
    pub async fn of_object(&self, kind: TagKind, key: &str) -> Result<Vec<String>, StoreError> {
        of_object_on(&self.db, kind, key).await
    }

    /// Replaces the tags `(kind, key)` carries with `wanted`, **silently dropping** every slug
    /// the store does not hold (issue #53: a loose binding, never an error). Returns what it
    /// now carries. Two saves of one object serialize on a transaction-level advisory lock on
    /// `(kind, key)` (the later one wins whole), and the insert ignores a row already there, so a
    /// concurrent assign never fails on the primary key. The object and the kept tags are
    /// share-locked so a concurrent delete of either cannot slip between the lookup and the
    /// insert; an object gone by then is `NotFound` (no orphan tags).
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
        tag_backing::lock_object(&txn, kind, key).await?;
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

    /// Forgets the tags of the definitions in `touched` (the objects a draft write or decision
    /// changed) that are neither a live row nor a pending version (issue #53): a draft-only space
    /// object — tagged right after its create — whose draft was withdrawn, discarded or rejected.
    /// A touched service also sweeps the api_calls no live service or pending service holds any
    /// more. Without this a later object of the same slug, even someone's personal one, would
    /// inherit them. One statement, run after the versions are written; an approved object (its
    /// live row) and a pending one keep theirs.
    pub async fn forget_unbacked<'a>(
        &self,
        touched: impl IntoIterator<Item = &'a ObjectKey>,
    ) -> Result<u64, StoreError> {
        let (kinds, slugs): (Vec<String>, Vec<String>) = touched
            .into_iter()
            .map(|(k, s)| (k.as_str().to_owned(), s.as_str().to_owned()))
            .unzip();
        if kinds.is_empty() {
            return Ok(0);
        }
        let api_calls = kinds.iter().any(|k| k == ObjectKind::Service.as_str());
        let res = self
            .db
            .execute(stmt(
                &tag_backing::forget_unbacked_sql(),
                vec![kinds.into(), slugs.into(), api_calls.into()],
            ))
            .await
            .map_err(db_err("tag::forget_unbacked"))?;
        Ok(res.rows_affected())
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
