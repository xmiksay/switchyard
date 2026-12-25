//! `versions`, `version_pins` and `change_sets` façade (roadmap 2c). Writes are `pub(crate)`:
//! only `versioning` proposes, closes and materializes versions, always inside its own
//! transaction under the drafts lock ([`VersionStore::lock`]).
//!
//! `versions.sealed` holds the secret of an object that has no approved version yet (AAD
//! `versions\0sealed\0<id>`); approval re-seals it into the live row (T7).

use std::collections::BTreeMap;
use std::str::FromStr;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, Set, Statement,
};
use uuid::Uuid;

use crate::entity::{change_sets, version_pins, versions};
use crate::model::{Decision, ObjectKind, Slug, VersionRecord, VersionStatus};
use crate::secret::{Aad, Sealed, Secret, SecretBackend};

use super::conn::Conn;
use super::{StoreError, db_err, parse_slug};

/// The advisory lock every draft write and decision takes, so the pending set a change is
/// computed against cannot move underneath it.
const DRAFTS_LOCK: i64 = 0x5359_4452_4146_5453; // "SYDRAFTS"

fn aad(id: Uuid) -> Aad<'static> {
    Aad {
        table: "versions",
        column: "sealed",
        row_id: id,
    }
}

#[derive(Clone)]
pub struct VersionStore<C> {
    db: C,
    secrets: Arc<dyn SecretBackend>,
}

impl<C: Conn> VersionStore<C> {
    pub fn new(db: C, secrets: Arc<dyn SecretBackend>) -> Self {
        Self { db, secrets }
    }

    /// Takes the drafts lock until the surrounding transaction ends.
    pub(crate) async fn lock(&self) -> Result<(), StoreError> {
        self.db
            .execute(Statement::from_sql_and_values(
                self.db.get_database_backend(),
                "SELECT pg_advisory_xact_lock($1)",
                [DRAFTS_LOCK.into()],
            ))
            .await
            .map_err(db_err("version::lock"))?;
        Ok(())
    }

    /// Every pending and approved version — the current state of every space object.
    pub async fn current(&self) -> Result<Vec<VersionRecord>, StoreError> {
        let rows = versions::Entity::find()
            .filter(versions::Column::Status.is_in(["pending", "approved"]))
            .order_by_asc(versions::Column::Kind)
            .order_by_asc(versions::Column::Slug)
            .all(&self.db)
            .await
            .map_err(db_err("version::current"))?;
        self.assemble(rows).await
    }

    /// The pending and approved versions of one object (`slug`) or of every object of `kind`.
    pub async fn current_of(
        &self,
        kind: ObjectKind,
        slug: Option<&Slug>,
    ) -> Result<Vec<VersionRecord>, StoreError> {
        let mut q = versions::Entity::find()
            .filter(versions::Column::Status.is_in(["pending", "approved"]))
            .filter(versions::Column::Kind.eq(kind.as_str()));
        if let Some(slug) = slug {
            q = q.filter(versions::Column::Slug.eq(slug.as_str()));
        }
        let rows = q
            .order_by_asc(versions::Column::Slug)
            .all(&self.db)
            .await
            .map_err(db_err("version::current_of"))?;
        self.assemble(rows).await
    }

    /// The `version_id` the live space row of `kind`/`slug` was materialized from.
    pub async fn live_version_id(
        &self,
        kind: ObjectKind,
        slug: &Slug,
    ) -> Result<Option<Uuid>, StoreError> {
        let table = super::plugin::live_table(kind);
        let row = self
            .db
            .query_one(Statement::from_sql_and_values(
                self.db.get_database_backend(),
                format!("SELECT version_id FROM {table} WHERE slug = $1 AND owner_id IS NULL"),
                [slug.as_str().into()],
            ))
            .await
            .map_err(db_err("version::live_version_id"))?;
        match row {
            None => Ok(None),
            Some(r) => r
                .try_get::<Option<Uuid>>("", "version_id")
                .map_err(db_err("version::live_version_id")),
        }
    }

    pub async fn get(&self, id: Uuid) -> Result<Option<VersionRecord>, StoreError> {
        let Some(row) = versions::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(db_err("version::get"))?
        else {
            return Ok(None);
        };
        Ok(self.assemble(vec![row]).await?.pop())
    }

    /// Every version of the object `kind`/`slug` has named, newest first.
    pub async fn history(
        &self,
        kind: ObjectKind,
        slug: &Slug,
    ) -> Result<Vec<VersionRecord>, StoreError> {
        let rows = versions::Entity::find()
            .filter(versions::Column::Kind.eq(kind.as_str()))
            .filter(versions::Column::Slug.eq(slug.as_str()))
            .order_by_desc(versions::Column::CreatedAt)
            .all(&self.db)
            .await
            .map_err(db_err("version::history"))?;
        self.assemble(rows).await
    }

    pub(crate) async fn insert(&self, rec: &VersionRecord) -> Result<(), StoreError> {
        versions::ActiveModel {
            id: Set(rec.id),
            object_id: Set(rec.object_id),
            kind: Set(rec.kind.as_str().to_owned()),
            slug: Set(rec.slug.as_str().to_owned()),
            status: Set(rec.status.as_str().to_owned()),
            deleted: Set(rec.deleted),
            content: Set(rec.content.clone()),
            hash: Set(rec.hash.clone()),
            sealed: Set(None),
            expires_at: Set(None),
            author_id: Set(rec.author),
            change_set_id: Set(rec.change_set),
            source_plugin_id: Set(rec.plugin),
            created_at: Set(rec.created_at.into()),
            updated_at: Set(rec.updated_at.into()),
        }
        .insert(&self.db)
        .await
        .map_err(super::in_use_err(
            "version::insert",
            format!("{} {:?}", rec.kind, rec.slug.as_str()),
        ))?;
        self.replace_pins(rec).await
    }

    /// Rewrites a pending version's content, hash, author and pins in place (its id stays).
    pub(crate) async fn update_pending(&self, rec: &VersionRecord) -> Result<(), StoreError> {
        versions::ActiveModel {
            id: Set(rec.id),
            deleted: Set(rec.deleted),
            content: Set(rec.content.clone()),
            hash: Set(rec.hash.clone()),
            author_id: Set(rec.author),
            source_plugin_id: Set(rec.plugin),
            updated_at: Set(Utc::now().into()),
            ..Default::default()
        }
        .update(&self.db)
        .await
        .map_err(db_err("version::update_pending"))?;
        self.replace_pins(rec).await
    }

    /// Removes a pending version of an object that was never approved (its draft is withdrawn).
    pub(crate) async fn delete_pending(&self, id: Uuid) -> Result<(), StoreError> {
        versions::Entity::delete_many()
            .filter(versions::Column::Id.eq(id))
            .filter(versions::Column::Status.eq("pending"))
            .exec(&self.db)
            .await
            .map_err(super::in_use_err(
                "version::delete_pending",
                "the draft".to_owned(),
            ))?;
        Ok(())
    }

    /// Closes `pending` with `decision`: writes the audit row and moves every version to the
    /// decision's status. An approval first supersedes `previous` (the objects' approved
    /// versions). Returns the change set id.
    pub(crate) async fn close(
        &self,
        pending: &[Uuid],
        previous: &[Uuid],
        decision: Decision,
        by: Option<Uuid>,
        set_hash: &str,
        four_eyes: bool,
    ) -> Result<Uuid, StoreError> {
        let id = Uuid::new_v4();
        change_sets::ActiveModel {
            id: Set(id),
            decision: Set(decision.as_str().to_owned()),
            set_hash: Set(set_hash.to_owned()),
            decided_by: Set(by),
            decided_at: Set(Utc::now().into()),
            four_eyes: Set(four_eyes),
        }
        .insert(&self.db)
        .await
        .map_err(db_err("version::close"))?;
        if decision == Decision::Approved && !previous.is_empty() {
            versions::Entity::update_many()
                .col_expr(versions::Column::Status, "superseded".into())
                .filter(versions::Column::Id.is_in(previous.iter().copied()))
                .exec(&self.db)
                .await
                .map_err(db_err("version::close"))?;
        }
        versions::Entity::update_many()
            .col_expr(versions::Column::Status, decision.status().as_str().into())
            .col_expr(versions::Column::ChangeSetId, Some(id).into())
            .col_expr(
                versions::Column::Sealed,
                Option::<serde_json::Value>::None.into(),
            )
            .filter(versions::Column::Id.is_in(pending.iter().copied()))
            .exec(&self.db)
            .await
            .map_err(db_err("version::close"))?;
        // A draft's state layer dies with its version's decision (design §5).
        for layer in pending {
            self.db
                .execute(Statement::from_sql_and_values(
                    self.db.get_database_backend(),
                    "DELETE FROM state_entries WHERE layer = $1",
                    [(*layer).into()],
                ))
                .await
                .map_err(db_err("version::close"))?;
        }
        Ok(id)
    }

    /// Stores (or clears) the secret riding with a not-yet-approved version.
    pub(crate) async fn set_sealed(
        &self,
        id: Uuid,
        secret: Option<&Secret>,
    ) -> Result<(), StoreError> {
        let sealed =
            match secret {
                None => None,
                Some(s) => Some(
                    serde_json::to_value(self.secrets.seal(&aad(id), s).await.map_err(|e| {
                        StoreError::Internal(format!("sealing a draft secret: {e}"))
                    })?)
                    .map_err(|e| StoreError::Internal(format!("encoding a draft secret: {e}")))?,
                ),
            };
        versions::ActiveModel {
            id: Set(id),
            sealed: Set(sealed),
            ..Default::default()
        }
        .update(&self.db)
        .await
        .map_err(db_err("version::set_sealed"))?;
        Ok(())
    }

    /// The secret and expiry riding with a not-yet-approved version.
    pub(crate) async fn sidecar(
        &self,
        id: Uuid,
    ) -> Result<(Option<Secret>, Option<DateTime<Utc>>), StoreError> {
        let row = versions::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(db_err("version::sidecar"))?
            .ok_or(StoreError::NotFound)?;
        let secret = match row.sealed {
            None => None,
            Some(v) => {
                let sealed: Sealed = serde_json::from_value(v)
                    .map_err(|e| StoreError::Malformed(format!("versions.sealed: {e}")))?;
                Some(
                    self.secrets
                        .open(&aad(id), &sealed)
                        .await
                        .map_err(|e| StoreError::Malformed(format!("versions.sealed: {e}")))?,
                )
            }
        };
        Ok((secret, row.expires_at.map(|t| t.with_timezone(&Utc))))
    }

    pub(crate) async fn set_expires_at(
        &self,
        id: Uuid,
        at: Option<DateTime<Utc>>,
    ) -> Result<(), StoreError> {
        versions::ActiveModel {
            id: Set(id),
            expires_at: Set(at.map(Into::into)),
            ..Default::default()
        }
        .update(&self.db)
        .await
        .map_err(db_err("version::set_expires_at"))?;
        Ok(())
    }

    /// Drops the pins a pending version holds (before it is withdrawn with its dependencies).
    pub(crate) async fn clear_pins(&self, id: Uuid) -> Result<(), StoreError> {
        version_pins::Entity::delete_many()
            .filter(version_pins::Column::VersionId.eq(id))
            .exec(&self.db)
            .await
            .map_err(db_err("version::clear_pins"))?;
        Ok(())
    }

    async fn replace_pins(&self, rec: &VersionRecord) -> Result<(), StoreError> {
        self.clear_pins(rec.id).await?;
        for (dep_object, dep_version) in &rec.pins {
            version_pins::ActiveModel {
                version_id: Set(rec.id),
                dep_object_id: Set(*dep_object),
                dep_version_id: Set(*dep_version),
            }
            .insert(&self.db)
            .await
            .map_err(db_err("version::replace_pins"))?;
        }
        Ok(())
    }

    async fn assemble(&self, rows: Vec<versions::Model>) -> Result<Vec<VersionRecord>, StoreError> {
        let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
        let mut pins: BTreeMap<Uuid, BTreeMap<Uuid, Uuid>> = BTreeMap::new();
        if !ids.is_empty() {
            for p in version_pins::Entity::find()
                .filter(version_pins::Column::VersionId.is_in(ids))
                .all(&self.db)
                .await
                .map_err(db_err("version::assemble"))?
            {
                pins.entry(p.version_id)
                    .or_default()
                    .insert(p.dep_object_id, p.dep_version_id);
            }
        }
        rows.into_iter()
            .map(|row| {
                Ok(VersionRecord {
                    id: row.id,
                    object_id: row.object_id,
                    kind: ObjectKind::from_str(&row.kind).map_err(StoreError::Malformed)?,
                    slug: parse_slug(&row.slug)?,
                    status: VersionStatus::from_str(&row.status).map_err(StoreError::Malformed)?,
                    deleted: row.deleted,
                    content: row.content,
                    hash: row.hash,
                    author: row.author_id,
                    change_set: row.change_set_id,
                    pins: pins.remove(&row.id).unwrap_or_default(),
                    has_sealed: row.sealed.is_some(),
                    plugin: row.source_plugin_id,
                    created_at: row.created_at.with_timezone(&Utc),
                    updated_at: row.updated_at.with_timezone(&Utc),
                })
            })
            .collect()
    }
}
