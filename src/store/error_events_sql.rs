//! The SQL half of `store::error_events` (#67): which rows of `runs`, `schedule_firings` and
//! `hook_deliveries` an [`ErrorEventFilter`] keeps, and the one query that pages over all three
//! ([`ErrorEventFilter::page_keys`]) — split from `error_events.rs` for the line cap.

use std::collections::BTreeSet;

use sea_orm::sea_query::{Alias, Expr, Order, Query, SelectStatement, UnionType};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QuerySelect, QueryTrait, Select};

use crate::entity::{hook_deliveries, runs, schedule_firings};

use super::error_events::{
    DELIVERY_FAILED, ErrorEventFilter, ErrorEventKind, FIRING_FAILED, RUN_FAILED, RunOwners,
};
use super::error_events_target::ErrorTarget;
use super::run::visibility_cond;

pub(super) const FIRING_SUBJECT: &str =
    "(SELECT s.slug FROM schedules s WHERE s.id = schedule_firings.schedule_id)";
pub(super) const DELIVERY_SUBJECT: &str =
    "(SELECT h.slug FROM hooks h WHERE h.id = hook_deliveries.hook_id)";
/// Neither a test run, a draft run, nor a run under one (a test's nested child, the agent its
/// script started): trying something out is not an error (#67 round 3). The literal SQL matches
/// m0025's `ix_runs_failed` predicate, so the index still applies. The walk up `parent_run_id`
/// is correlated, so it only climbs from the failed rows the index already narrowed to.
const NOT_A_TRY: &str = "runs.channel <> 'test' AND NOT runs.draft AND NOT EXISTS ( \
     WITH RECURSIVE up(id, parent_run_id, channel, draft) AS ( \
       SELECT p.id, p.parent_run_id, p.channel, p.draft FROM runs p \
        WHERE p.id = runs.parent_run_id \
       UNION SELECT p.id, p.parent_run_id, p.channel, p.draft FROM runs p \
        JOIN up ON p.id = up.parent_run_id) \
     SELECT 1 FROM up WHERE up.channel = 'test' OR up.draft)";
const RUN_TEXT: &str = "concat_ws(' ', runs.endpoint_slug, runs.target_slug, runs.tool_name, \
     runs.status, jsonb_path_query_array(runs.errors, 'lax $.**.kind')::text, \
     jsonb_path_query_array(runs.errors, 'lax $.**.message')::text)";

/// Every term occurs in `text` (an SQL expression).
fn text_cond(text: &str, terms: &[String]) -> Condition {
    terms.iter().fold(Condition::all(), |c, term| {
        c.add(Expr::cust_with_values(
            format!("strpos(lower({text}), $1) > 0"),
            [term.clone()],
        ))
    })
}

/// The source's failed statuses the filter keeps; `None` when it keeps none of them.
fn statuses(all: &[&'static str], wanted: &BTreeSet<String>) -> Option<Vec<&'static str>> {
    let kept: Vec<&'static str> = all
        .iter()
        .copied()
        .filter(|s| wanted.is_empty() || wanted.contains(*s))
        .collect();
    (!kept.is_empty()).then_some(kept)
}

fn owners_cond(owners: &RunOwners) -> Option<Condition> {
    let mut any = Condition::any();
    if owners.space {
        any = any.add(runs::Column::OwnerId.is_null());
    }
    if let Some(user) = owners.user {
        any = any.add(runs::Column::OwnerId.eq(user));
    }
    (owners.space || owners.user.is_some()).then_some(any)
}

/// The largest offset Postgres takes (`bigint`); anything past it is past every row anyway.
pub(super) fn sql_offset(offset: u64) -> u64 {
    offset.min(i64::MAX.unsigned_abs())
}

/// One source's page keys: `kind` (the [`ErrorEventKind`] as an int), `id`, `at`.
fn keys_of<E: EntityTrait>(
    q: Select<E>,
    kind: ErrorEventKind,
    id: E::Column,
    at: E::Column,
) -> SelectStatement {
    q.select_only()
        .column_as(Expr::cust(format!("{}", kind as i32)), "kind")
        .column_as(id, "id")
        .column_as(at, "at")
        .into_query()
}

impl ErrorEventFilter {
    /// The keys of the window `offset..offset + limit`, ordered by `at` (newest first unless
    /// `oldest_first`) then id, over every source in one `UNION ALL`: Postgres skips the offset
    /// and only `limit` light rows come back, whatever the offset. `None`: no source applies.
    pub(super) fn page_keys(&self, offset: u64, limit: u64) -> Option<SelectStatement> {
        let sources = [
            self.runs().map(|q| {
                keys_of(
                    q,
                    ErrorEventKind::Run,
                    runs::Column::Id,
                    runs::Column::CreatedAt,
                )
            }),
            self.firings().map(|q| {
                keys_of(
                    q,
                    ErrorEventKind::Firing,
                    schedule_firings::Column::Id,
                    schedule_firings::Column::FiredAt,
                )
            }),
            self.deliveries().map(|q| {
                keys_of(
                    q,
                    ErrorEventKind::Delivery,
                    hook_deliveries::Column::Id,
                    hook_deliveries::Column::ReceivedAt,
                )
            }),
        ];
        let mut sources = sources.into_iter().flatten();
        let mut all = sources.next()?;
        all.unions(sources.map(|s| (UnionType::All, s)));
        let order = if self.oldest_first {
            Order::Asc
        } else {
            Order::Desc
        };
        Some(
            Query::select()
                .columns([Alias::new("kind"), Alias::new("id"), Alias::new("at")])
                .from_subquery(all, Alias::new("e"))
                .order_by(Alias::new("at"), order)
                .order_by(Alias::new("id"), Order::Asc)
                .offset(sql_offset(offset))
                .limit(limit)
                .to_owned(),
        )
    }

    fn wants(&self, kind: ErrorEventKind) -> bool {
        self.kinds.is_empty() || self.kinds.contains(&kind)
    }

    fn wants_target(&self, target: ErrorTarget) -> bool {
        self.targets.is_empty() || self.targets.contains(&target)
    }

    /// The `runs.target_kind`s the `target` filter keeps; `None` when it keeps none.
    fn run_target_kinds(&self) -> Option<Vec<&'static str>> {
        let kinds: Vec<&'static str> = ErrorTarget::ALL
            .into_iter()
            .filter(|t| self.wants_target(*t))
            .flat_map(|t| t.run_target_kinds().iter().copied())
            .collect();
        (!kinds.is_empty()).then_some(kinds)
    }

    pub(super) fn runs(&self) -> Option<Select<runs::Entity>> {
        if !self.wants(ErrorEventKind::Run) {
            return None;
        }
        let (visibility, owners) = self.runs.as_ref()?;
        let failed = statuses(&RUN_FAILED, &self.statuses)?;
        let mut cond = Condition::all()
            .add(runs::Column::Status.is_in(failed))
            .add(Expr::cust(NOT_A_TRY));
        if !self.targets.is_empty() {
            cond = cond.add(runs::Column::TargetKind.is_in(self.run_target_kinds()?));
        }
        let cond = cond
            .add(owners_cond(owners)?)
            .add(visibility_cond(visibility))
            .add(text_cond(RUN_TEXT, &self.terms));
        Some(runs::Entity::find().filter(cond))
    }

    pub(super) fn firings(&self) -> Option<Select<schedule_firings::Entity>> {
        if !self.triggers
            || !self.wants(ErrorEventKind::Firing)
            || !self.wants_target(ErrorTarget::Schedule)
        {
            return None;
        }
        let failed = statuses(&FIRING_FAILED, &self.statuses)?;
        let text = format!(
            "concat_ws(' ', {FIRING_SUBJECT}, schedule_firings.status, schedule_firings.error)"
        );
        let cond = Condition::all()
            .add(schedule_firings::Column::Status.is_in(failed))
            .add(text_cond(&text, &self.terms));
        Some(schedule_firings::Entity::find().filter(cond))
    }

    pub(super) fn deliveries(&self) -> Option<Select<hook_deliveries::Entity>> {
        if !self.triggers
            || !self.wants(ErrorEventKind::Delivery)
            || !self.wants_target(ErrorTarget::Hook)
        {
            return None;
        }
        let failed = statuses(&DELIVERY_FAILED, &self.statuses)?;
        let text = format!(
            "concat_ws(' ', {DELIVERY_SUBJECT}, hook_deliveries.status, hook_deliveries.error, \
             hook_deliveries.event_type, hook_deliveries.delivery_id)"
        );
        let cond = Condition::all()
            .add(hook_deliveries::Column::Status.is_in(failed))
            .add(text_cond(&text, &self.terms));
        Some(hook_deliveries::Entity::find().filter(cond))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_narrow_each_source() {
        let none = BTreeSet::new();
        assert_eq!(statuses(&RUN_FAILED, &none), Some(RUN_FAILED.to_vec()));
        let missed = BTreeSet::from(["missed".to_owned()]);
        assert_eq!(statuses(&FIRING_FAILED, &missed), Some(vec!["missed"]));
        assert_eq!(statuses(&RUN_FAILED, &missed), None);
    }

    #[test]
    fn an_offset_fits_a_bigint() {
        assert_eq!(sql_offset(7), 7);
        assert_eq!(sql_offset(u64::MAX), 9_223_372_036_854_775_807);
    }

    #[test]
    fn owners_need_one_side() {
        assert!(owners_cond(&RunOwners::default()).is_none());
        assert!(
            owners_cond(&RunOwners {
                space: true,
                user: None
            })
            .is_some()
        );
    }
}
