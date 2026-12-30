//! The events half of the Errors section (#67): what failed, read from the three tables that
//! already record it — failed runs (`runs`), schedule firings that did not start a run
//! (`schedule_firings`) and hook deliveries that ended badly (`hook_deliveries`). Nothing is
//! stored for the section itself, so an event disappears with its row (`server::retention`).
//!
//! Each source is filtered, ordered and counted in SQL (partial indexes of m0025); a page is
//! the first `offset + limit` rows of each source merged in memory ([`merge`]) — one ordering
//! (`at`, then id) over three tables, without a `UNION` that would have to re-render the run
//! log's visibility condition by hand.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use sea_orm::prelude::DateTimeWithTimeZone;
use sea_orm::sea_query::{Expr, SimpleExpr};
use sea_orm::{
    ColumnTrait, DatabaseConnection, EntityTrait, FromQueryResult, PaginatorTrait, QueryOrder,
    QuerySelect, Select,
};
use serde_json::Value;
use uuid::Uuid;

use crate::entity::{hook_deliveries, runs, schedule_firings};
use crate::model::Scope;

use super::error_events_sql::{DELIVERY_SUBJECT, FIRING_SUBJECT};
use super::{RunVisibility, StoreError, db_err};

/// A run that ended in one of these failed (a cancel is someone's decision, not a failure).
pub const RUN_FAILED: [&str; 4] = ["failed", "timed_out", "interrupted", "expired"];
/// A firing in one of these started no run.
pub const FIRING_FAILED: [&str; 2] = ["refused", "missed"];
/// A delivery in one of these ended without a successful run.
pub const DELIVERY_FAILED: [&str; 2] = ["failed", "refused"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ErrorEventKind {
    Run,
    Firing,
    Delivery,
}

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

/// What a caller is shown and what the query keeps.
#[derive(Debug, Clone)]
pub struct ErrorEventFilter {
    /// `None`: no runs at all.
    pub runs: Option<(RunVisibility, RunOwners)>,
    /// Firings and deliveries (space-only triggers).
    pub triggers: bool,
    /// Empty: every kind.
    pub kinds: BTreeSet<ErrorEventKind>,
    /// Empty: every failed status of each source.
    pub statuses: BTreeSet<String>,
    /// Lower-cased; every one must occur in one of the event's text fields.
    pub terms: Vec<String>,
    pub oldest_first: bool,
}

#[derive(Clone)]
pub struct ErrorEventStore {
    db: DatabaseConnection,
}

#[derive(FromQueryResult)]
struct RunRow {
    id: Uuid,
    owner_id: Option<Uuid>,
    created_at: DateTimeWithTimeZone,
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

fn ordered<E: EntityTrait>(
    q: Select<E>,
    at: impl ColumnTrait,
    id: impl ColumnTrait,
    oldest_first: bool,
) -> Select<E> {
    let q = if oldest_first {
        q.order_by_asc(at)
    } else {
        q.order_by_desc(at)
    };
    q.order_by_asc(id)
}

impl ErrorEventStore {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// How many events `filter` keeps.
    pub async fn count(&self, filter: &ErrorEventFilter) -> Result<u64, StoreError> {
        let err = db_err("error_events::count");
        let mut total = 0;
        if let Some(q) = filter.runs() {
            total += q.count(&self.db).await.map_err(&err)?;
        }
        if let Some(q) = filter.firings() {
            total += q.count(&self.db).await.map_err(&err)?;
        }
        if let Some(q) = filter.deliveries() {
            total += q.count(&self.db).await.map_err(&err)?;
        }
        Ok(total)
    }

    /// The window `offset..offset + limit` of the events `filter` keeps, newest first unless
    /// `oldest_first`; ties by id.
    pub async fn page(
        &self,
        filter: &ErrorEventFilter,
        offset: u64,
        limit: u64,
    ) -> Result<Vec<ErrorEvent>, StoreError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let head = offset.saturating_add(limit);
        let err = db_err("error_events::page");
        let mut sources = Vec::new();
        if let Some(q) = filter.runs() {
            let rows = ordered(
                q,
                runs::Column::CreatedAt,
                runs::Column::Id,
                filter.oldest_first,
            )
            .select_only()
            .columns([
                runs::Column::Id,
                runs::Column::OwnerId,
                runs::Column::CreatedAt,
                runs::Column::Status,
                runs::Column::TargetSlug,
                runs::Column::Errors,
                runs::Column::EndpointSlug,
                runs::Column::TargetKind,
                runs::Column::ToolName,
                runs::Column::Channel,
                runs::Column::ParentRunId,
            ])
            .limit(head)
            .into_model::<RunRow>()
            .all(&self.db)
            .await
            .map_err(&err)?;
            sources.push(rows.into_iter().map(run_event).collect());
        }
        if let Some(q) = filter.firings() {
            let rows = ordered(
                q,
                schedule_firings::Column::FiredAt,
                schedule_firings::Column::Id,
                filter.oldest_first,
            )
            .select_only()
            .column(schedule_firings::Column::Id)
            .column_as(schedule_firings::Column::FiredAt, "at")
            .column(schedule_firings::Column::Status)
            .column_as(Expr::cust(FIRING_SUBJECT), "subject")
            .column(schedule_firings::Column::RunId)
            .column(schedule_firings::Column::Error)
            .column_as(null_text(), "event_type")
            .limit(head)
            .into_model::<TriggerRow>()
            .all(&self.db)
            .await
            .map_err(&err)?;
            sources.push(
                rows.into_iter()
                    .map(|r| trigger_event(ErrorEventKind::Firing, r))
                    .collect(),
            );
        }
        if let Some(q) = filter.deliveries() {
            let rows = ordered(
                q,
                hook_deliveries::Column::ReceivedAt,
                hook_deliveries::Column::Id,
                filter.oldest_first,
            )
            .select_only()
            .column(hook_deliveries::Column::Id)
            .column_as(hook_deliveries::Column::ReceivedAt, "at")
            .column(hook_deliveries::Column::Status)
            .column_as(Expr::cust(DELIVERY_SUBJECT), "subject")
            .column(hook_deliveries::Column::RunId)
            .column(hook_deliveries::Column::Error)
            .column(hook_deliveries::Column::EventType)
            .limit(head)
            .into_model::<TriggerRow>()
            .all(&self.db)
            .await
            .map_err(&err)?;
            sources.push(
                rows.into_iter()
                    .map(|r| trigger_event(ErrorEventKind::Delivery, r))
                    .collect(),
            );
        }
        Ok(merge(sources, filter.oldest_first)
            .into_iter()
            .skip(usize::try_from(offset).unwrap_or(usize::MAX))
            .take(usize::try_from(limit).unwrap_or(usize::MAX))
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
        at: r.created_at.into(),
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

/// The sources' rows in one order: `at` (newest first unless `oldest_first`), then id
/// ascending — the order each source's own query already has.
fn merge(sources: Vec<Vec<ErrorEvent>>, oldest_first: bool) -> Vec<ErrorEvent> {
    let mut all: Vec<ErrorEvent> = sources.into_iter().flatten().collect();
    all.sort_by(|a, b| {
        let by_at = a.at.cmp(&b.at);
        let by_at = if oldest_first { by_at } else { by_at.reverse() };
        match by_at {
            Ordering::Equal => a.id.cmp(&b.id),
            other => other,
        }
    });
    all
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
    fn merge_orders_by_time_then_id() {
        let runs = vec![
            event(ErrorEventKind::Run, 30, 5),
            event(ErrorEventKind::Run, 10, 1),
        ];
        let firings = vec![
            event(ErrorEventKind::Firing, 30, 2),
            event(ErrorEventKind::Firing, 20, 9),
        ];
        let ids = |v: Vec<ErrorEvent>| v.iter().map(|e| e.id.as_u128()).collect::<Vec<_>>();
        assert_eq!(
            ids(merge(vec![runs.clone(), firings.clone()], false)),
            vec![2, 5, 9, 1]
        );
        assert_eq!(ids(merge(vec![runs, firings], true)), vec![1, 9, 2, 5]);
    }
}
