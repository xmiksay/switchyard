//! The events half of the Errors section (#67): what failed, read from the three tables that
//! already record it — failed runs (`runs`), schedule firings that did not start a run
//! (`schedule_firings`) and hook deliveries that ended badly (`hook_deliveries`). Nothing is
//! stored for the section itself, so an event disappears with its row (`server::retention`).
//!
//! Each source is filtered and counted in SQL (partial indexes of m0025, re-keyed by m0028); a
//! page is one `UNION ALL` of the sources' keys `(kind, id, at)` ordered, offset and limited in
//! Postgres (`ErrorEventFilter::page_keys`), then the page's rows read by id — memory stays one
//! page however deep the offset.
//!
//! An event is dated by when it failed (#88): a run by its `finished_at` (its `created_at` while
//! it has none), a delivery by its `finished_at` (its `received_at` likewise), a firing by its
//! `fired_at` — a failed firing never runs, so it fails when it fires.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use sea_orm::prelude::DateTimeWithTimeZone;
use sea_orm::sea_query::{Expr, SimpleExpr};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DbErr, EntityTrait, FromQueryResult,
    PaginatorTrait, QueryFilter, QuerySelect, Select,
};
use serde_json::Value;
use uuid::Uuid;

use crate::entity::{hook_deliveries, runs, schedule_firings};
use crate::model::Scope;

use super::error_events_kind::ErrorEventKind;
use super::error_events_sql::{DELIVERY_AT, DELIVERY_SUBJECT, FIRING_SUBJECT};
use super::error_events_target::ErrorTarget;
use super::{RunVisibility, StoreError, db_err};

/// One failure. `subject` is what failed: a run's target slug, a firing's schedule slug, a
/// delivery's hook slug.
#[derive(Debug, Clone, PartialEq)]
pub struct ErrorEvent {
    pub kind: ErrorEventKind,
    pub id: Uuid,
    pub at: DateTime<Utc>,
    pub scope: Scope,
    pub status: String,
    pub subject: String,
    /// The run itself, or the run a firing or delivery started.
    pub run_id: Option<Uuid>,
    /// A run's `errors` (what `GET /api/runs/{id}` shows).
    pub errors: Option<Value>,
    /// A firing's or delivery's `error`.
    pub error: Option<String>,
    pub endpoint_slug: Option<String>,
    pub target_kind: Option<String>,
    pub tool_name: Option<String>,
    pub channel: Option<String>,
    pub parent_run_id: Option<Uuid>,
    /// A delivery's event type.
    pub event_type: Option<String>,
}

/// Whose runs: the space's and/or one user's personal ones.
#[derive(Debug, Clone, Default)]
pub struct RunOwners {
    pub space: bool,
    pub user: Option<Uuid>,
}

/// Which space triggers' firings or deliveries: every one, or only those of these slugs (none
/// when empty — the default).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerSlugs {
    All,
    Only(BTreeSet<String>),
}

impl Default for TriggerSlugs {
    fn default() -> Self {
        Self::Only(BTreeSet::new())
    }
}

impl TriggerSlugs {
    pub fn is_none(&self) -> bool {
        matches!(self, Self::Only(s) if s.is_empty())
    }
}

/// What a caller is shown and what the query keeps.
#[derive(Debug, Clone)]
pub struct ErrorEventFilter {
    /// `None`: no runs at all.
    pub runs: Option<(RunVisibility, RunOwners)>,
    /// Whose firings (space-only schedules).
    pub schedules: TriggerSlugs,
    /// Whose deliveries (space-only hooks).
    pub hooks: TriggerSlugs,
    /// Empty: every kind.
    pub kinds: BTreeSet<ErrorEventKind>,
    /// Empty: every target (the badge kind an event counts on, [`ErrorTarget`]).
    pub targets: BTreeSet<ErrorTarget>,
    /// Empty: every failed status of each source.
    pub statuses: BTreeSet<String>,
    /// Lower-cased; every one must occur in one of the event's text fields.
    pub terms: Vec<String>,
    pub oldest_first: bool,
}

#[derive(Clone)]
pub struct ErrorEventStore {
    pub(super) db: DatabaseConnection,
}

#[derive(FromQueryResult)]
struct RunRow {
    id: Uuid,
    owner_id: Option<Uuid>,
    created_at: DateTimeWithTimeZone,
    finished_at: Option<DateTimeWithTimeZone>,
    status: String,
    target_slug: String,
    errors: Option<Value>,
    endpoint_slug: Option<String>,
    target_kind: String,
    tool_name: String,
    channel: String,
    parent_run_id: Option<Uuid>,
}

#[derive(FromQueryResult)]
struct TriggerRow {
    id: Uuid,
    at: DateTimeWithTimeZone,
    status: String,
    subject: Option<String>,
    run_id: Option<Uuid>,
    error: Option<String>,
    event_type: Option<String>,
}

#[derive(FromQueryResult)]
struct KeyRow {
    kind: i32,
    id: Uuid,
}

pub(super) async fn count_of<E>(db: &DatabaseConnection, q: Option<Select<E>>) -> Result<u64, DbErr>
where
    E: EntityTrait,
    E::Model: Sync,
{
    match q {
        Some(q) => q.count(db).await,
        None => Ok(0),
    }
}

impl ErrorEventStore {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// How many events `filter` keeps.
    pub async fn count(&self, filter: &ErrorEventFilter) -> Result<u64, StoreError> {
        let (runs, firings, deliveries) = tokio::try_join!(
            count_of(&self.db, filter.runs()),
            count_of(&self.db, filter.firings()),
            count_of(&self.db, filter.deliveries()),
        )
        .map_err(db_err("error_events::count"))?;
        Ok(runs + firings + deliveries)
    }

    /// The window `offset..offset + limit` of the events `filter` keeps, newest first unless
    /// `oldest_first`; ties by id. An offset past the last event is an empty page.
    pub async fn page(
        &self,
        filter: &ErrorEventFilter,
        offset: u64,
        limit: u64,
    ) -> Result<Vec<ErrorEvent>, StoreError> {
        let err = db_err("error_events::page");
        let Some(keys) = filter.page_keys(offset, limit).filter(|_| limit > 0) else {
            return Ok(Vec::new());
        };
        let stmt = self.db.get_database_backend().build(&keys);
        let keys: Vec<(ErrorEventKind, Uuid)> = KeyRow::find_by_statement(stmt)
            .all(&self.db)
            .await
            .map_err(&err)?
            .into_iter()
            .filter_map(|k| {
                Some((
                    *ErrorEventKind::ALL.get(usize::try_from(k.kind).ok()?)?,
                    k.id,
                ))
            })
            .collect();
        let ids = |kind| -> Vec<Uuid> {
            keys.iter()
                .filter(|(k, _)| *k == kind)
                .map(|(_, id)| *id)
                .collect()
        };
        let (runs, firings, deliveries) = tokio::try_join!(
            self.runs(ids(ErrorEventKind::Run)),
            self.firings(ids(ErrorEventKind::Firing)),
            self.deliveries(ids(ErrorEventKind::Delivery)),
        )
        .map_err(&err)?;
        let events = [runs, firings, deliveries].into_iter().flatten().collect();
        Ok(in_key_order(&keys, events))
    }

    async fn runs(&self, ids: Vec<Uuid>) -> Result<Vec<ErrorEvent>, DbErr> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows = runs::Entity::find()
            .filter(runs::Column::Id.is_in(ids))
            .select_only()
            .columns([
                runs::Column::Id,
                runs::Column::OwnerId,
                runs::Column::CreatedAt,
                runs::Column::FinishedAt,
                runs::Column::Status,
                runs::Column::TargetSlug,
                runs::Column::Errors,
                runs::Column::EndpointSlug,
                runs::Column::TargetKind,
                runs::Column::ToolName,
                runs::Column::Channel,
                runs::Column::ParentRunId,
            ])
            .into_model::<RunRow>()
            .all(&self.db)
            .await?;
        Ok(rows.into_iter().map(run_event).collect())
    }

    async fn firings(&self, ids: Vec<Uuid>) -> Result<Vec<ErrorEvent>, DbErr> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows = schedule_firings::Entity::find()
            .filter(schedule_firings::Column::Id.is_in(ids))
            .select_only()
            .column(schedule_firings::Column::Id)
            .column_as(schedule_firings::Column::FiredAt, "at")
            .column(schedule_firings::Column::Status)
            .column_as(Expr::cust(FIRING_SUBJECT), "subject")
            .column(schedule_firings::Column::RunId)
            .column(schedule_firings::Column::Error)
            .column_as(null_text(), "event_type")
            .into_model::<TriggerRow>()
            .all(&self.db)
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| trigger_event(ErrorEventKind::Firing, r))
            .collect())
    }

    async fn deliveries(&self, ids: Vec<Uuid>) -> Result<Vec<ErrorEvent>, DbErr> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows = hook_deliveries::Entity::find()
            .filter(hook_deliveries::Column::Id.is_in(ids))
            .select_only()
            .column(hook_deliveries::Column::Id)
            .column_as(Expr::cust(DELIVERY_AT), "at")
            .column(hook_deliveries::Column::Status)
            .column_as(Expr::cust(DELIVERY_SUBJECT), "subject")
            .column(hook_deliveries::Column::RunId)
            .column(hook_deliveries::Column::Error)
            .column(hook_deliveries::Column::EventType)
            .into_model::<TriggerRow>()
            .all(&self.db)
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| trigger_event(ErrorEventKind::Delivery, r))
            .collect())
    }
}

fn null_text() -> SimpleExpr {
    Expr::cust("NULL::text")
}

fn run_event(r: RunRow) -> ErrorEvent {
    ErrorEvent {
        kind: ErrorEventKind::Run,
        id: r.id,
        // When it failed: the same `RUN_AT` the page is ordered by.
        at: r.finished_at.unwrap_or(r.created_at).into(),
        scope: r.owner_id.map_or(Scope::Space, Scope::User),
        status: r.status,
        subject: r.target_slug,
        run_id: Some(r.id),
        errors: r.errors,
        error: None,
        endpoint_slug: r.endpoint_slug,
        target_kind: Some(r.target_kind),
        tool_name: Some(r.tool_name),
        channel: Some(r.channel),
        parent_run_id: r.parent_run_id,
        event_type: None,
    }
}

fn trigger_event(kind: ErrorEventKind, r: TriggerRow) -> ErrorEvent {
    ErrorEvent {
        kind,
        id: r.id,
        at: r.at.into(),
        scope: Scope::Space,
        status: r.status,
        subject: r.subject.unwrap_or_default(),
        run_id: r.run_id,
        errors: None,
        error: r.error,
        endpoint_slug: None,
        target_kind: None,
        tool_name: None,
        channel: None,
        parent_run_id: None,
        event_type: r.event_type,
    }
}

/// `events` in the order of `keys` (the page query's); a row deleted between the two queries
/// is left out.
fn in_key_order(keys: &[(ErrorEventKind, Uuid)], events: Vec<ErrorEvent>) -> Vec<ErrorEvent> {
    let mut by_key: BTreeMap<(ErrorEventKind, Uuid), ErrorEvent> =
        events.into_iter().map(|e| ((e.kind, e.id), e)).collect();
    keys.iter().filter_map(|k| by_key.remove(k)).collect()
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn event(kind: ErrorEventKind, secs: i64, id: u128) -> ErrorEvent {
        ErrorEvent {
            kind,
            id: Uuid::from_u128(id),
            at: Utc.timestamp_opt(secs, 0).single().expect("valid time"),
            scope: Scope::Space,
            status: "failed".into(),
            subject: "x".into(),
            run_id: None,
            errors: None,
            error: None,
            endpoint_slug: None,
            target_kind: None,
            tool_name: None,
            channel: None,
            parent_run_id: None,
            event_type: None,
        }
    }

    #[test]
    fn a_page_keeps_the_key_order_and_drops_vanished_rows() {
        let keys = [
            (ErrorEventKind::Firing, Uuid::from_u128(2)),
            (ErrorEventKind::Run, Uuid::from_u128(5)),
            (ErrorEventKind::Run, Uuid::from_u128(7)),
            (ErrorEventKind::Delivery, Uuid::from_u128(1)),
        ];
        let events = vec![
            event(ErrorEventKind::Delivery, 10, 1),
            event(ErrorEventKind::Run, 30, 5),
            event(ErrorEventKind::Firing, 30, 2),
        ];
        let ids: Vec<u128> = in_key_order(&keys, events)
            .iter()
            .map(|e| e.id.as_u128())
            .collect();
        assert_eq!(ids, vec![2, 5, 1]);
    }
}
