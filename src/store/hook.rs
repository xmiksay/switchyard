//! `hooks` façade (roadmap Fáze 3). Hooks are not versioned (approvals: `admin` changes a space
//! hook at once), so this store writes the live row directly. The secret is sealed under AAD
//! `hooks\0secret\0<id>` and only ever leaves through [`HookStore::secret`], which the intake
//! alone calls; every read model carries `has_secret` instead (I4).
//!
//! Generic over [`Conn`] so an approval can re-check every trigger inside its own transaction
//! ([`HookStore::set_problems`]).

use std::sync::Arc;

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter,
    QueryOrder, Set,
};
use serde_json::Value;
use uuid::Uuid;

use crate::entity::{hooks, scripts};
use crate::model::{HookDef, HookLimits, Scope, Slug, TriggerTarget, Verify};
use crate::secret::{Aad, Sealed, Secret, SecretBackend};

use super::conn::Conn;
use super::{StoreError, db_err, in_scope, parse_slug, slug_taken};

fn aad(id: Uuid) -> Aad<'static> {
    Aad {
        table: "hooks",
        column: "secret",
        row_id: id,
    }
}

/// What a hook is created or replaced with. Its slug and scope never change.
#[derive(Debug, Clone)]
pub struct HookWrite {
    pub description: Option<String>,
    /// The script it starts, by slug (`None`: none yet).
    pub script: Option<Slug>,
    pub verify: Verify,
    pub limits: HookLimits,
    pub enabled: bool,
}

#[derive(Clone)]
pub struct HookStore<C = DatabaseConnection> {
    pub(super) db: C,
    pub(super) secrets: Arc<dyn SecretBackend>,
}

impl<C: Conn> HookStore<C> {
    pub fn new(db: C, secrets: Arc<dyn SecretBackend>) -> Self {
        Self { db, secrets }
    }

    pub async fn create(
        &self,
        slug: &Slug,
        scope: Scope,
        write: &HookWrite,
        created_by: Option<Uuid>,
    ) -> Result<HookDef, StoreError> {
        if self.get(slug).await?.is_some() {
            return Err(slug_taken("hook", slug));
        }
        let id = Uuid::new_v4();
        let script_id = target_id(&self.db, scope, write.script.as_ref()).await?;
        hooks::ActiveModel {
            id: Set(id),
            slug: Set(slug.as_str().to_owned()),
            scope_kind: Set(scope.kind().as_db().to_owned()),
            owner_id: Set(scope.owner_id()),
            created_by: Set(created_by),
            enabled: Set(false),
            ..fields(write, script_id)?
        }
        .insert(&self.db)
        .await
        .map_err(db_err("hook::create"))?;
        // Enabling needs the secret first (`ck_hooks_enabled`): a create is always disabled.
        self.get(slug).await?.ok_or(StoreError::NotFound)
    }

    /// Replaces the hook's settings. Enabling one without a secret is a conflict.
    pub async fn update(&self, id: Uuid, write: &HookWrite) -> Result<HookDef, StoreError> {
        let row = self.row(id).await?;
        let scope = Scope::from_owner(row.owner_id);
        if write.enabled && row.secret.is_none() {
            return Err(StoreError::Conflict(
                "a hook cannot be enabled before its secret is set".to_owned(),
            ));
        }
        let script_id = target_id(&self.db, scope, write.script.as_ref()).await?;
        hooks::ActiveModel {
            id: Set(id),
            enabled: Set(write.enabled),
            updated_at: Set(Utc::now().into()),
            ..fields(write, script_id)?
        }
        .update(&self.db)
        .await
        .map_err(db_err("hook::update"))?;
        to_model(&self.db, self.row(id).await?).await
    }

    /// Seals and stores the hook's secret and forgets its kept body fingerprints.
    pub async fn set_secret(&self, id: Uuid, secret: &Secret) -> Result<(), StoreError> {
        let sealed = self
            .secrets
            .seal(&aad(id), secret)
            .await
            .map_err(|e| StoreError::Internal(format!("sealing a hook secret: {e}")))?;
        let sealed = serde_json::to_value(sealed)
            .map_err(|e| StoreError::Internal(format!("encoding a hook secret: {e}")))?;
        hooks::ActiveModel {
            id: Set(id),
            secret: Set(Some(sealed)),
            updated_at: Set(Utc::now().into()),
            ..Default::default()
        }
        .update(&self.db)
        .await
        .map_err(db_err("hook::set_secret"))?;
        // Old signatures no longer pass, so the body fingerprints kept past retention go.
        self.db
            .execute(sea_orm::Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "DELETE FROM hook_seen_bodies WHERE hook_id = $1",
                [id.into()],
            ))
            .await
            .map_err(db_err("hook::set_secret"))?;
        Ok(())
    }

    /// The hook's secret, opened — only the intake verifies with it.
    pub async fn secret(&self, id: Uuid) -> Result<Option<Secret>, StoreError> {
        let Some(sealed) = self.row(id).await?.secret else {
            return Ok(None);
        };
        let sealed: Sealed = serde_json::from_value(sealed)
            .map_err(|e| StoreError::Malformed(format!("hooks.secret: {e}")))?;
        let secret = self
            .secrets
            .open(&aad(id), &sealed)
            .await
            .map_err(|e| StoreError::Malformed(format!("hooks.secret: {e}")))?;
        Ok(Some(secret))
    }

    /// Stores why the hook may not fire (empty: it may).
    pub async fn set_problems(&self, id: Uuid, problems: &[String]) -> Result<(), StoreError> {
        hooks::ActiveModel {
            id: Set(id),
            problems: Set(super::strings_to_json(problems)),
            ..Default::default()
        }
        .update(&self.db)
        .await
        .map_err(db_err("hook::set_problems"))?;
        Ok(())
    }

    pub async fn by_id(&self, id: Uuid) -> Result<Option<HookDef>, StoreError> {
        let row = hooks::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(db_err("hook::by_id"))?;
        match row {
            Some(row) => Ok(Some(to_model(&self.db, row).await?)),
            None => Ok(None),
        }
    }

    /// The hook `slug`, in whatever scope holds it (slugs are global, the URL names only it).
    pub async fn get(&self, slug: &Slug) -> Result<Option<HookDef>, StoreError> {
        let row = hooks::Entity::find()
            .filter(hooks::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("hook::get"))?;
        match row {
            Some(row) => Ok(Some(to_model(&self.db, row).await?)),
            None => Ok(None),
        }
    }

    pub async fn list(&self, scope: Scope) -> Result<Vec<HookDef>, StoreError> {
        let rows = hooks::Entity::find()
            .filter(in_scope(hooks::Column::OwnerId, scope))
            .order_by_asc(hooks::Column::Slug)
            .all(&self.db)
            .await
            .map_err(db_err("hook::list"))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(to_model(&self.db, row).await?);
        }
        Ok(out)
    }

    /// Every hook, in every scope — what an approval re-checks.
    pub async fn all(&self) -> Result<Vec<HookDef>, StoreError> {
        let rows = hooks::Entity::find()
            .order_by_asc(hooks::Column::Slug)
            .all(&self.db)
            .await
            .map_err(db_err("hook::all"))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(to_model(&self.db, row).await?);
        }
        Ok(out)
    }

    pub async fn delete(&self, id: Uuid) -> Result<(), StoreError> {
        hooks::Entity::delete_by_id(id)
            .exec(&self.db)
            .await
            .map_err(db_err("hook::delete"))?;
        Ok(())
    }

    /// A trigger owner's claims and whether they hold a trigger grant — what an approval's
    /// re-check needs about them, read in its own transaction.
    pub async fn owner_context(&self, user_id: Uuid) -> Result<(Vec<String>, bool), StoreError> {
        let row = self
            .db
            .query_one(sea_orm::Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT u.permissions, EXISTS (SELECT 1 FROM grants g \
                 WHERE g.user_id = u.id AND g.kind = 'trigger') AS has_grant \
                 FROM users u WHERE u.id = $1",
                [user_id.into()],
            ))
            .await
            .map_err(db_err("hook::owner_context"))?;
        let Some(row) = row else {
            return Ok((Vec::new(), false));
        };
        let perms: Value = row
            .try_get("", "permissions")
            .map_err(db_err("hook::owner_context"))?;
        let has_grant: bool = row
            .try_get("", "has_grant")
            .map_err(db_err("hook::owner_context"))?;
        Ok((super::json_string_array(&perms, "permissions")?, has_grant))
    }

    async fn row(&self, id: Uuid) -> Result<hooks::Model, StoreError> {
        hooks::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(db_err("hook::row"))?
            .ok_or(StoreError::NotFound)
    }
}

fn fields(write: &HookWrite, script_id: Option<Uuid>) -> Result<hooks::ActiveModel, StoreError> {
    let verify = serde_json::to_value(&write.verify)
        .map_err(|e| StoreError::Internal(format!("encoding hooks.verify: {e}")))?;
    let l = write.limits;
    let int = |v: u32| i32::try_from(v).unwrap_or(i32::MAX);
    Ok(hooks::ActiveModel {
        description: Set(write.description.clone()),
        script_id: Set(script_id),
        verify: Set(verify),
        max_payload_bytes: Set(int(l.max_payload_bytes)),
        max_concurrent: Set(int(l.max_concurrent)),
        max_pending: Set(int(l.max_pending)),
        max_attempts: Set(int(l.max_attempts)),
        ..Default::default()
    })
}

/// The id of the script a trigger in `scope` may target: a space trigger only a space script; a
/// personal one its owner's own script or a space script (Rozhodnutí 3). Anything else — another
/// user's script included — is "not found".
pub(crate) async fn target_id<C: ConnectionTrait>(
    db: &C,
    scope: Scope,
    script: Option<&Slug>,
) -> Result<Option<Uuid>, StoreError> {
    let Some(slug) = script else {
        return Ok(None);
    };
    let row = scripts::Entity::find()
        .filter(scripts::Column::Slug.eq(slug.as_str()))
        .one(db)
        .await
        .map_err(db_err("trigger::target_id"))?;
    match row {
        Some(r) if r.owner_id.is_none() || r.owner_id == scope.owner_id() => Ok(Some(r.id)),
        _ => Err(StoreError::Conflict(format!(
            "script {:?} does not exist",
            slug.as_str()
        ))),
    }
}

/// The trigger's target script, by id.
pub(crate) async fn target_of<C: ConnectionTrait>(
    db: &C,
    script_id: Option<Uuid>,
) -> Result<Option<TriggerTarget>, StoreError> {
    let Some(id) = script_id else {
        return Ok(None);
    };
    let row = scripts::Entity::find_by_id(id)
        .one(db)
        .await
        .map_err(db_err("trigger::target_of"))?;
    match row {
        Some(r) => Ok(Some(TriggerTarget {
            script: parse_slug(&r.slug)?,
            scope: Scope::from_owner(r.owner_id),
        })),
        None => Ok(None),
    }
}

pub(crate) fn problems_of(value: &Value) -> Result<Vec<String>, StoreError> {
    super::json_string_array(value, "problems")
}

fn count(v: i32, column: &str) -> Result<u32, StoreError> {
    u32::try_from(v).map_err(|_| StoreError::Malformed(format!("hooks.{column} is negative")))
}

async fn to_model<C: Conn>(db: &C, row: hooks::Model) -> Result<HookDef, StoreError> {
    let verify: Verify = serde_json::from_value(row.verify.clone())
        .map_err(|e| StoreError::Malformed(format!("hooks.verify: {e}")))?;
    Ok(HookDef {
        id: row.id,
        slug: parse_slug(&row.slug)?,
        scope: Scope::from_owner(row.owner_id),
        description: row.description.clone(),
        target: target_of(db, row.script_id).await?,
        verify,
        has_secret: row.secret.is_some(),
        limits: HookLimits {
            max_payload_bytes: count(row.max_payload_bytes, "max_payload_bytes")?,
            max_concurrent: count(row.max_concurrent, "max_concurrent")?,
            max_pending: count(row.max_pending, "max_pending")?,
            max_attempts: count(row.max_attempts, "max_attempts")?,
        },
        enabled: row.enabled,
        problems: problems_of(&row.problems)?,
        created_at: row.created_at.into(),
        updated_at: row.updated_at.into(),
    })
}
