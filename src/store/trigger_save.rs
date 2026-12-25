//! Saving a hook or schedule whole: the definition, a hook's secret and enabling, and the
//! problems its check found go in **one** transaction, so a failing later step never leaves a
//! row holding its slug or a new definition next to stale `problems` (a disabled trigger saved
//! with problems would otherwise read as not broken).

use uuid::Uuid;

use crate::model::{HookDef, ScheduleDef, Scope, Slug};
use crate::secret::Secret;

use super::conn::{Conn, TxConn};
use super::{HookStore, HookWrite, ScheduleStore, ScheduleWrite, StoreError, db_err};

impl<C: Conn> HookStore<C> {
    /// Creates the hook with its secret, then enables it if `write.enabled` (the secret must be
    /// there first, `ck_hooks_enabled`), and stores `problems`.
    pub async fn create_with(
        &self,
        slug: &Slug,
        scope: Scope,
        write: &HookWrite,
        secret: Option<&Secret>,
        problems: &[String],
        created_by: Option<Uuid>,
    ) -> Result<HookDef, StoreError> {
        let txn = self.db.begin().await.map_err(db_err("hook::create_with"))?;
        let hooks = HookStore::new(TxConn(&txn), self.secrets.clone());
        let created = hooks.create(slug, scope, write, created_by).await?;
        if let Some(secret) = secret {
            hooks.set_secret(created.id, secret).await?;
        }
        if write.enabled {
            hooks.update(created.id, write).await?;
        }
        hooks.set_problems(created.id, problems).await?;
        let saved = hooks.by_id(created.id).await?.ok_or(StoreError::NotFound)?;
        txn.commit().await.map_err(db_err("hook::create_with"))?;
        Ok(saved)
    }

    /// Replaces the hook's settings, its secret when given, and its `problems`.
    pub async fn update_with(
        &self,
        id: Uuid,
        write: &HookWrite,
        secret: Option<&Secret>,
        problems: &[String],
    ) -> Result<HookDef, StoreError> {
        let txn = self.db.begin().await.map_err(db_err("hook::update_with"))?;
        let hooks = HookStore::new(TxConn(&txn), self.secrets.clone());
        if let Some(secret) = secret {
            hooks.set_secret(id, secret).await?;
        }
        hooks.update(id, write).await?;
        hooks.set_problems(id, problems).await?;
        let saved = hooks.by_id(id).await?.ok_or(StoreError::NotFound)?;
        txn.commit().await.map_err(db_err("hook::update_with"))?;
        Ok(saved)
    }
}

impl<C: Conn> ScheduleStore<C> {
    pub async fn create_with(
        &self,
        slug: &Slug,
        scope: Scope,
        write: &ScheduleWrite,
        problems: &[String],
        created_by: Option<Uuid>,
    ) -> Result<ScheduleDef, StoreError> {
        let txn = self
            .db
            .begin()
            .await
            .map_err(db_err("schedule::create_with"))?;
        let schedules = ScheduleStore::new(TxConn(&txn));
        let created = schedules.create(slug, scope, write, created_by).await?;
        schedules.set_problems(created.id, problems).await?;
        let saved = schedules.get(slug).await?.ok_or(StoreError::NotFound)?;
        txn.commit()
            .await
            .map_err(db_err("schedule::create_with"))?;
        Ok(saved)
    }

    pub async fn update_with(
        &self,
        id: Uuid,
        write: &ScheduleWrite,
        problems: &[String],
    ) -> Result<ScheduleDef, StoreError> {
        let txn = self
            .db
            .begin()
            .await
            .map_err(db_err("schedule::update_with"))?;
        let schedules = ScheduleStore::new(TxConn(&txn));
        // Problems first: `update` reads the row back whole.
        schedules.set_problems(id, problems).await?;
        let saved = schedules.update(id, write).await?;
        txn.commit()
            .await
            .map_err(db_err("schedule::update_with"))?;
        Ok(saved)
    }
}
