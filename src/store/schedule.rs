//! `schedules` façade (roadmap Fáze 3); firings and the tick transaction live in `firing.rs`.
//! Like hooks, schedules are not versioned. The scheduler's tick runs inside one transaction ([`ScheduleStore::tick`]): the due
//! schedules are locked `FOR UPDATE SKIP LOCKED`, each due time is recorded once (`UNIQUE
//! (schedule_id, scheduled_for)`) and `next_run_at` moves on before the commit — so a firing is
//! never doubled, and one lost to a crash between the commit and the run is visible (T6).

use chrono::{DateTime, Utc};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter,
    QueryOrder, Set,
};
use serde_json::Value;
use uuid::Uuid;

use crate::entity::schedules;
use crate::model::{ScheduleDef, Scope, Slug};

use super::conn::Conn;
use super::hook::{problems_of, target_id, target_of};
use super::{StoreError, db_err, in_scope, parse_slug, slug_taken};

/// What a schedule is created or replaced with. `next_run_at` is `Some` exactly when enabled.
#[derive(Debug, Clone)]
pub struct ScheduleWrite {
    pub description: Option<String>,
    pub script: Option<Slug>,
    pub args: Value,
    pub cron: String,
    pub timezone: String,
    pub next_run_at: Option<DateTime<Utc>>,
}

#[derive(Clone)]
pub struct ScheduleStore<C = DatabaseConnection> {
    pub(super) db: C,
}

impl<C: Conn> ScheduleStore<C> {
    pub fn new(db: C) -> Self {
        Self { db }
    }

    pub async fn create(
        &self,
        slug: &Slug,
        scope: Scope,
        write: &ScheduleWrite,
        created_by: Option<Uuid>,
    ) -> Result<ScheduleDef, StoreError> {
        if self.get(slug).await?.is_some() {
            return Err(slug_taken("schedule", slug));
        }
        let script_id = target_id(&self.db, scope, write.script.as_ref()).await?;
        schedules::ActiveModel {
            id: Set(Uuid::new_v4()),
            slug: Set(slug.as_str().to_owned()),
            scope_kind: Set(scope.kind().as_db().to_owned()),
            owner_id: Set(scope.owner_id()),
            created_by: Set(created_by),
            ..fields(write, script_id)
        }
        .insert(&self.db)
        .await
        .map_err(db_err("schedule::create"))?;
        self.get(slug).await?.ok_or(StoreError::NotFound)
    }

    pub async fn update(&self, id: Uuid, write: &ScheduleWrite) -> Result<ScheduleDef, StoreError> {
        let row = self.row(id).await?;
        let script_id = target_id(
            &self.db,
            Scope::from_owner(row.owner_id),
            write.script.as_ref(),
        )
        .await?;
        schedules::ActiveModel {
            id: Set(id),
            updated_at: Set(Utc::now().into()),
            ..fields(write, script_id)
        }
        .update(&self.db)
        .await
        .map_err(db_err("schedule::update"))?;
        to_model(&self.db, self.row(id).await?).await
    }

    pub async fn set_problems(&self, id: Uuid, problems: &[String]) -> Result<(), StoreError> {
        schedules::ActiveModel {
            id: Set(id),
            problems: Set(super::strings_to_json(problems)),
            ..Default::default()
        }
        .update(&self.db)
        .await
        .map_err(db_err("schedule::set_problems"))?;
        Ok(())
    }

    pub async fn get(&self, slug: &Slug) -> Result<Option<ScheduleDef>, StoreError> {
        let row = schedules::Entity::find()
            .filter(schedules::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("schedule::get"))?;
        match row {
            Some(row) => Ok(Some(to_model(&self.db, row).await?)),
            None => Ok(None),
        }
    }

    pub async fn list(&self, scope: Scope) -> Result<Vec<ScheduleDef>, StoreError> {
        let rows = schedules::Entity::find()
            .filter(in_scope(schedules::Column::OwnerId, scope))
            .order_by_asc(schedules::Column::Slug)
            .all(&self.db)
            .await
            .map_err(db_err("schedule::list"))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(to_model(&self.db, row).await?);
        }
        Ok(out)
    }

    /// Every schedule, in every scope — what an approval re-checks.
    pub async fn all(&self) -> Result<Vec<ScheduleDef>, StoreError> {
        let rows = schedules::Entity::find()
            .order_by_asc(schedules::Column::Slug)
            .all(&self.db)
            .await
            .map_err(db_err("schedule::all"))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(to_model(&self.db, row).await?);
        }
        Ok(out)
    }

    pub async fn delete(&self, id: Uuid) -> Result<(), StoreError> {
        schedules::Entity::delete_by_id(id)
            .exec(&self.db)
            .await
            .map_err(db_err("schedule::delete"))?;
        Ok(())
    }

    async fn row(&self, id: Uuid) -> Result<schedules::Model, StoreError> {
        schedules::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(db_err("schedule::row"))?
            .ok_or(StoreError::NotFound)
    }
}

fn fields(write: &ScheduleWrite, script_id: Option<Uuid>) -> schedules::ActiveModel {
    schedules::ActiveModel {
        description: Set(write.description.clone()),
        script_id: Set(script_id),
        args: Set(write.args.clone()),
        cron: Set(write.cron.clone()),
        timezone: Set(write.timezone.clone()),
        enabled: Set(write.next_run_at.is_some()),
        next_run_at: Set(write.next_run_at.map(Into::into)),
        ..Default::default()
    }
}

pub(super) async fn to_model<C: ConnectionTrait>(
    db: &C,
    row: schedules::Model,
) -> Result<ScheduleDef, StoreError> {
    Ok(ScheduleDef {
        id: row.id,
        slug: parse_slug(&row.slug)?,
        scope: Scope::from_owner(row.owner_id),
        description: row.description,
        target: target_of(db, row.script_id).await?,
        args: row.args,
        cron: row.cron,
        timezone: row.timezone,
        enabled: row.enabled,
        next_run_at: row.next_run_at.map(Into::into),
        problems: problems_of(&row.problems)?,
        created_at: row.created_at.into(),
        updated_at: row.updated_at.into(),
    })
}
