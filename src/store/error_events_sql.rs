//! The SQL half of `store::error_events` (#67): which rows of `runs`, `schedule_firings` and
//! `hook_deliveries` an [`ErrorEventFilter`] keeps — split from `error_events.rs` for the line
//! cap.

use std::collections::BTreeSet;

use sea_orm::sea_query::Expr;
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, Select};

use crate::entity::{hook_deliveries, runs, schedule_firings};

use super::error_events::{
    DELIVERY_FAILED, ErrorEventFilter, ErrorEventKind, FIRING_FAILED, RUN_FAILED, RunOwners,
};
use super::run::visibility_cond;

pub(super) const FIRING_SUBJECT: &str =
    "(SELECT s.slug FROM schedules s WHERE s.id = schedule_firings.schedule_id)";
pub(super) const DELIVERY_SUBJECT: &str =
    "(SELECT h.slug FROM hooks h WHERE h.id = hook_deliveries.hook_id)";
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

impl ErrorEventFilter {
    fn wants(&self, kind: ErrorEventKind) -> bool {
        self.kinds.is_empty() || self.kinds.contains(&kind)
    }

    pub(super) fn runs(&self) -> Option<Select<runs::Entity>> {
        if !self.wants(ErrorEventKind::Run) {
            return None;
        }
        let (visibility, owners) = self.runs.as_ref()?;
        let failed = statuses(&RUN_FAILED, &self.statuses)?;
        let cond = Condition::all()
            .add(runs::Column::Status.is_in(failed))
            .add(owners_cond(owners)?)
            .add(visibility_cond(visibility))
            .add(text_cond(RUN_TEXT, &self.terms));
        Some(runs::Entity::find().filter(cond))
    }

    pub(super) fn firings(&self) -> Option<Select<schedule_firings::Entity>> {
        if !self.triggers || !self.wants(ErrorEventKind::Firing) {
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
        if !self.triggers || !self.wants(ErrorEventKind::Delivery) {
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
