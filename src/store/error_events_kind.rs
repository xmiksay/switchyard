//! The Errors section's event kinds and their failed statuses (#67, #88) — the one list the
//! store's SQL (`error_events_sql`, m0025/m0028's partial index predicates) and the API's
//! `kind`/`status` facets (`server::api::errors_view`) both read.

/// A run that ended in one of these failed (a cancel is someone's decision, not a failure).
pub const RUN_FAILED: [&str; 4] = ["failed", "timed_out", "interrupted", "expired"];
/// A firing in one of these started no run.
pub const FIRING_FAILED: [&str; 2] = ["refused", "missed"];
/// A delivery in one of these ended without a successful run.
pub const DELIVERY_FAILED: [&str; 2] = ["failed", "refused"];
/// Every failed status of any kind, as the `status` facet takes them: the union of the three
/// lists above, each once (tested).
pub const FAILED_STATUSES: [&str; 6] = [
    "failed",
    "timed_out",
    "interrupted",
    "expired",
    "refused",
    "missed",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ErrorEventKind {
    Run,
    Firing,
    Delivery,
}

impl ErrorEventKind {
    pub const ALL: [ErrorEventKind; 3] = [Self::Run, Self::Firing, Self::Delivery];
    /// [`Self::ALL`] as the wire takes them (the `kind` facet, an event's `kind`).
    pub const NAMES: [&'static str; 3] = ["run", "firing", "delivery"];

    pub fn as_str(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// The statuses an event of this kind counts as failed in.
    pub fn failed(self) -> &'static [&'static str] {
        match self {
            Self::Run => &RUN_FAILED,
            Self::Firing => &FIRING_FAILED,
            Self::Delivery => &DELIVERY_FAILED,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn kinds_index_by_their_discriminant_and_parse_back() {
        for (i, k) in ErrorEventKind::ALL.into_iter().enumerate() {
            assert_eq!(k as usize, i);
            assert_eq!(ErrorEventKind::parse(k.as_str()), Some(k));
        }
        assert_eq!(ErrorEventKind::parse("runs"), None);
    }

    #[test]
    fn the_status_facet_is_the_union_of_every_kinds_failed_statuses() {
        let union: BTreeSet<&str> = ErrorEventKind::ALL
            .into_iter()
            .flat_map(|k| k.failed().iter().copied())
            .collect();
        let facet: BTreeSet<&str> = FAILED_STATUSES.into_iter().collect();
        assert_eq!(facet, union);
        assert_eq!(facet.len(), FAILED_STATUSES.len(), "each status once");
    }
}
