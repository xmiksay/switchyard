//! The badge kinds of the Errors section (#67 round 3): the object kind a failure counts on in
//! the navigation, and `GET /api/errors/count`'s per-kind events as grouped counts — one
//! `GROUP BY runs.target_kind` and one count each for firings and deliveries, never a round
//! trip per kind.
//!
//! A run counts on its target (`runs.target_kind`): a script, command or agent on itself, a
//! nested endpoint's tool on that endpoint — and a method (`api_call`, an instance's method
//! called through an endpoint) on `endpoint` too: the endpoint is the object a caller reached
//! and the one the run is listed under; an instance has no run log of its own. A firing counts
//! on its schedule, a delivery on its hook. An instance, a runner, a service, an api_call (as a
//! definition: its runs count on their endpoint) and a skill have broken state only.

use std::collections::BTreeMap;

use sea_orm::sea_query::Expr;
use sea_orm::{DbErr, FromQueryResult, QuerySelect};

use crate::entity::runs;

use super::error_events::{ErrorEventFilter, ErrorEventStore, count_of};
use super::{StoreError, db_err};

/// The object kind a broken item or a failure counts on — every kind with a nav entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ErrorTarget {
    Endpoint,
    Script,
    Command,
    Agent,
    Instance,
    Hook,
    Schedule,
    Runner,
    Service,
    ApiCall,
    Skill,
}

impl ErrorTarget {
    pub const ALL: [ErrorTarget; 11] = [
        Self::Endpoint,
        Self::Script,
        Self::Command,
        Self::Agent,
        Self::Instance,
        Self::Hook,
        Self::Schedule,
        Self::Runner,
        Self::Service,
        Self::ApiCall,
        Self::Skill,
    ];
    /// [`Self::ALL`] as the wire takes them (the `target` facet, the badge's `kinds`).
    pub const NAMES: [&'static str; 11] = [
        "endpoint", "script", "command", "agent", "instance", "hook", "schedule", "runner",
        "service", "api_call", "skill",
    ];

    pub fn as_str(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.as_str() == s)
    }

    /// The `runs.target_kind`s whose failures count on this kind.
    pub fn run_target_kinds(self) -> &'static [&'static str] {
        match self {
            Self::Endpoint => &["endpoint", "api_call"],
            Self::Script => &["script"],
            Self::Command => &["command"],
            Self::Agent => &["agent"],
            Self::Instance
            | Self::Hook
            | Self::Schedule
            | Self::Runner
            | Self::Service
            | Self::ApiCall
            | Self::Skill => &[],
        }
    }

    fn of_run_target_kind(kind: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|t| t.run_target_kinds().contains(&kind))
    }
}

#[derive(FromQueryResult)]
struct TargetCount {
    target_kind: String,
    n: i64,
}

impl ErrorEventStore {
    /// How many events `filter` keeps, per kind they count on. Every event counts on exactly
    /// one kind, so the values add up to [`Self::count`].
    pub async fn count_by_target(
        &self,
        filter: &ErrorEventFilter,
    ) -> Result<BTreeMap<ErrorTarget, u64>, StoreError> {
        let (runs, firings, deliveries) = tokio::try_join!(
            self.runs_by_target(filter),
            count_of(&self.db, filter.firings()),
            count_of(&self.db, filter.deliveries()),
        )
        .map_err(db_err("error_events::count_by_target"))?;
        let mut out = runs;
        for (target, n) in [
            (ErrorTarget::Schedule, firings),
            (ErrorTarget::Hook, deliveries),
        ] {
            if n > 0 {
                *out.entry(target).or_default() += n;
            }
        }
        Ok(out)
    }

    async fn runs_by_target(
        &self,
        filter: &ErrorEventFilter,
    ) -> Result<BTreeMap<ErrorTarget, u64>, DbErr> {
        let Some(q) = filter.runs() else {
            return Ok(BTreeMap::new());
        };
        let rows = q
            .select_only()
            .column(runs::Column::TargetKind)
            .column_as(Expr::cust("count(*)"), "n")
            .group_by(runs::Column::TargetKind)
            .into_model::<TargetCount>()
            .all(&self.db)
            .await?;
        let mut out = BTreeMap::new();
        for row in rows {
            // The CHECK on `runs.target_kind` leaves nothing unmapped; an unknown one would
            // still count in the total, so it goes on the endpoint the run was called through.
            let target =
                ErrorTarget::of_run_target_kind(&row.target_kind).unwrap_or(ErrorTarget::Endpoint);
            *out.entry(target).or_default() += row.n.unsigned_abs();
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_index_by_discriminant_and_parse_back() {
        for (i, t) in ErrorTarget::ALL.into_iter().enumerate() {
            assert_eq!(t as usize, i);
            assert_eq!(ErrorTarget::parse(t.as_str()), Some(t));
        }
        assert_eq!(ErrorTarget::parse("api_calls"), None);
    }

    #[test]
    fn every_run_target_kind_counts_on_one_kind() {
        // The values `runs_target_kind_check` (m0009) allows.
        for (kind, target) in [
            ("api_call", ErrorTarget::Endpoint),
            ("endpoint", ErrorTarget::Endpoint),
            ("script", ErrorTarget::Script),
            ("command", ErrorTarget::Command),
            ("agent", ErrorTarget::Agent),
        ] {
            assert_eq!(
                ErrorTarget::of_run_target_kind(kind),
                Some(target),
                "{kind}"
            );
        }
    }
}
