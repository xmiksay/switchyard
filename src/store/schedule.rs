//! `schedules` / `schedule_firings` façade (roadmap Fáze 3). Like hooks, schedules are not
//! versioned. The scheduler's tick runs inside one transaction ([`ScheduleStore::tick`]): the due
//! schedules are locked `FOR UPDATE SKIP LOCKED`, each due time is recorded once (`UNIQUE
//! (schedule_id, scheduled_for)`) and `next_run_at` moves on before the commit — so a firing is
//! never doubled, and one lost to a crash between the commit and the run is visible (T6).

use chrono::{DateTime, Utc};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Set, Statement,
    TransactionTrait,
};
use serde_json::Value;
use uuid::Uuid;

use crate::entity::{schedule_firings, schedules};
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

/// `schedule_firings.status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FiringStatus {
    Started,
    Skipped,
    Missed,
    Refused,
    Manual,
}

impl FiringStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            FiringStatus::Started => "started",
            FiringStatus::Skipped => "skipped",
            FiringStatus::Missed => "missed",
            FiringStatus::Refused => "refused",
            FiringStatus::Manual => "manual",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FiringRecord {
    pub id: Uuid,
    pub scheduled_for: DateTime<Utc>,
    pub fired_at: DateTime<Utc>,
    pub status: String,
    pub run_id: Option<Uuid>,
    pub error: Option<String>,
}

#[derive(Clone)]
pub struct ScheduleStore<C = DatabaseConnection> {
    db: C,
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

impl ScheduleStore {
    /// Opens a scheduler tick: one transaction for claiming, recording and advancing.
    pub async fn tick(&self) -> Result<Tick, StoreError> {
        let txn = self.db.begin().await.map_err(db_err("schedule::tick"))?;
        Ok(Tick { txn })
    }

    /// The earliest due time of any enabled schedule.
    pub async fn next_due(&self) -> Result<Option<DateTime<Utc>>, StoreError> {
        let row = schedules::Entity::find()
            .filter(schedules::Column::Enabled.eq(true))
            .order_by_asc(schedules::Column::NextRunAt)
            .one(&self.db)
            .await
            .map_err(db_err("schedule::next_due"))?;
        Ok(row.and_then(|r| r.next_run_at).map(Into::into))
    }

    /// A schedule's firings, newest first.
    pub async fn firings(
        &self,
        schedule_id: Uuid,
        limit: u64,
    ) -> Result<Vec<FiringRecord>, StoreError> {
        let rows = schedule_firings::Entity::find()
            .filter(schedule_firings::Column::ScheduleId.eq(schedule_id))
            .order_by_desc(schedule_firings::Column::FiredAt)
            .limit(limit)
            .all(&self.db)
            .await
            .map_err(db_err("schedule::firings"))?;
        Ok(rows.into_iter().map(firing_to_model).collect())
    }

    /// Records a firing outside a tick ("run now"); `None` if that due time already has one.
    pub async fn record_firing(
        &self,
        schedule_id: Uuid,
        scheduled_for: DateTime<Utc>,
        status: FiringStatus,
        error: Option<&str>,
    ) -> Result<Option<Uuid>, StoreError> {
        record(&self.db, schedule_id, scheduled_for, status, error).await
    }

    /// Links a started firing to its run, or marks it refused with `error`.
    pub async fn settle_firing(
        &self,
        id: Uuid,
        run_id: Option<Uuid>,
        error: Option<&str>,
    ) -> Result<(), StoreError> {
        let mut active = schedule_firings::ActiveModel {
            id: Set(id),
            run_id: Set(run_id),
            error: Set(error.map(str::to_owned)),
            ..Default::default()
        };
        if run_id.is_none() {
            active.status = Set(FiringStatus::Refused.as_str().to_owned());
        }
        active
            .update(&self.db)
            .await
            .map_err(db_err("schedule::settle_firing"))?;
        Ok(())
    }

    /// Whether the run of the schedule's last `started` / `manual` firing is still going — the
    /// overlap rule (a new firing is `skipped`).
    pub async fn running(&self, schedule_id: Uuid) -> Result<bool, StoreError> {
        running(&self.db, schedule_id).await
    }

    /// At start: firings a crash left `started` without a run are `refused` (at most once, T6).
    pub async fn refuse_orphans(&self) -> Result<u64, StoreError> {
        let res = self
            .db
            .execute(Statement::from_string(
                DatabaseBackend::Postgres,
                "UPDATE schedule_firings SET status = 'refused', \
                 error = 'interrupted before start' \
                 WHERE status IN ('started', 'manual') AND run_id IS NULL",
            ))
            .await
            .map_err(db_err("schedule::refuse_orphans"))?;
        Ok(res.rows_affected())
    }

    /// Deletes firings older than `before`.
    pub async fn purge_firings(&self, before: DateTime<Utc>) -> Result<u64, StoreError> {
        let res = schedule_firings::Entity::delete_many()
            .filter(schedule_firings::Column::FiredAt.lt(before))
            .exec(&self.db)
            .await
            .map_err(db_err("schedule::purge_firings"))?;
        Ok(res.rows_affected)
    }
}

/// One scheduler tick's transaction. Dropping it without [`Tick::commit`] rolls everything back.
pub struct Tick {
    txn: DatabaseTransaction,
}

impl Tick {
    /// Enabled schedules due at `now`, locked for this tick.
    pub async fn due(&self, now: DateTime<Utc>) -> Result<Vec<ScheduleDef>, StoreError> {
        let rows = schedules::Entity::find()
            .filter(schedules::Column::Enabled.eq(true))
            .filter(schedules::Column::NextRunAt.lte(now))
            .order_by_asc(schedules::Column::NextRunAt)
            .lock_with_behavior(
                sea_orm::sea_query::LockType::Update,
                sea_orm::sea_query::LockBehavior::SkipLocked,
            )
            .all(&self.txn)
            .await
            .map_err(db_err("schedule::due"))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(to_model(&self.txn, row).await?);
        }
        Ok(out)
    }

    pub async fn record(
        &self,
        schedule_id: Uuid,
        scheduled_for: DateTime<Utc>,
        status: FiringStatus,
        error: Option<&str>,
    ) -> Result<Option<Uuid>, StoreError> {
        record(&self.txn, schedule_id, scheduled_for, status, error).await
    }

    pub async fn running(&self, schedule_id: Uuid) -> Result<bool, StoreError> {
        running(&self.txn, schedule_id).await
    }

    /// Moves the schedule on to `next` (`None`: no further due time; it is switched off).
    pub async fn advance(&self, id: Uuid, next: Option<DateTime<Utc>>) -> Result<(), StoreError> {
        schedules::ActiveModel {
            id: Set(id),
            next_run_at: Set(next.map(Into::into)),
            enabled: Set(next.is_some()),
            ..Default::default()
        }
        .update(&self.txn)
        .await
        .map_err(db_err("schedule::advance"))?;
        Ok(())
    }

    pub async fn commit(self) -> Result<(), StoreError> {
        self.txn.commit().await.map_err(db_err("schedule::commit"))
    }
}

async fn record<C: ConnectionTrait>(
    db: &C,
    schedule_id: Uuid,
    scheduled_for: DateTime<Utc>,
    status: FiringStatus,
    error: Option<&str>,
) -> Result<Option<Uuid>, StoreError> {
    let row = db
        .query_one(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO schedule_firings (schedule_id, scheduled_for, status, error) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (schedule_id, scheduled_for) DO NOTHING RETURNING id",
            [
                schedule_id.into(),
                scheduled_for.into(),
                status.as_str().into(),
                error.map(str::to_owned).into(),
            ],
        ))
        .await
        .map_err(db_err("schedule::record"))?;
    match row {
        Some(r) => Ok(Some(
            r.try_get::<Uuid>("", "id")
                .map_err(db_err("schedule::record"))?,
        )),
        None => Ok(None),
    }
}

async fn running<C: ConnectionTrait>(db: &C, schedule_id: Uuid) -> Result<bool, StoreError> {
    let row = db
        .query_one(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT EXISTS (SELECT 1 FROM schedule_firings f JOIN runs r ON r.id = f.run_id \
             WHERE f.schedule_id = $1 AND f.status IN ('started', 'manual') \
             AND r.status IN ('queued', 'running')) AS busy",
            [schedule_id.into()],
        ))
        .await
        .map_err(db_err("schedule::running"))?;
    match row {
        Some(r) => r
            .try_get::<bool>("", "busy")
            .map_err(db_err("schedule::running")),
        None => Ok(false),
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

fn firing_to_model(row: schedule_firings::Model) -> FiringRecord {
    FiringRecord {
        id: row.id,
        scheduled_for: row.scheduled_for.into(),
        fired_at: row.fired_at.into(),
        status: row.status,
        run_id: row.run_id,
        error: row.error,
    }
}

async fn to_model<C: ConnectionTrait>(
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
