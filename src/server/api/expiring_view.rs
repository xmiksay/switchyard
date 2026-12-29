//! The wire shape of `GET /api/expiring` (#66) and its pure half: which bucket an expiry falls
//! in, what the horizon drops, the counts the nav badge shows. Metadata only — no item carries a
//! token, hash, credential or sealed value.

use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::model::ScopeKind;

/// How far ahead the report looks: an item expiring later is not listed.
pub const HORIZON_DAYS: i64 = 30;
/// The urgent bucket.
pub const WEEK_DAYS: i64 = 7;

/// Disjoint: `expired` (at or before now), `week` (within 7 days), `month` (within 30 days).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Bucket {
    Expired,
    Week,
    Month,
}

impl Bucket {
    /// `None`: beyond the horizon, not reported.
    pub fn of(expires_at: DateTime<Utc>, now: DateTime<Utc>) -> Option<Self> {
        if expires_at <= now {
            Some(Self::Expired)
        } else if expires_at <= now + Duration::days(WEEK_DAYS) {
            Some(Self::Week)
        } else if expires_at <= now + Duration::days(HORIZON_DAYS) {
            Some(Self::Month)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    /// A personal access token (`/api/tokens`).
    ServiceToken,
    /// A space system token (`/api/tokens?scope=space`, admin).
    SpaceToken,
    /// An authorization's credential (`/api/authorizations/{slug}`).
    Authorization,
    /// A runner's token (`/api/runners`).
    Runner,
    /// An MCP client's OAuth connection (`/api/grants` when it has a grant).
    McpClient,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExpiringItem {
    pub kind: ItemKind,
    /// What the existing routes take: a token's, runner's or OAuth client's uuid, an
    /// authorization's slug.
    pub id: String,
    /// A token's label, a runner's or authorization's name, an OAuth client's name.
    pub name: String,
    pub scope: ScopeKind,
    pub expires_at: DateTime<Utc>,
    pub bucket: Bucket,
    /// `authorization`: `token` | `app` | `delegated`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authorization_kind: Option<&'static str>,
    /// `authorization`: whether it exists only as a never-approved space draft (its expiry is
    /// the draft's).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<bool>,
    /// `mcp_client`: the MCP grant revoking it ends the connection (`DELETE /api/grants/{id}`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grant_id: Option<Uuid>,
}

impl ExpiringItem {
    /// `None` when `expires_at` lies beyond the horizon.
    pub fn new(
        kind: ItemKind,
        id: String,
        name: String,
        scope: ScopeKind,
        expires_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Option<Self> {
        Some(Self {
            kind,
            id,
            name,
            scope,
            expires_at,
            bucket: Bucket::of(expires_at, now)?,
            authorization_kind: None,
            draft: None,
            grant_id: None,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub expired: usize,
    pub week: usize,
    pub month: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExpiryReport {
    pub now: DateTime<Utc>,
    pub counts: Counts,
    /// Soonest first.
    pub items: Vec<ExpiringItem>,
}

impl ExpiryReport {
    pub fn new(now: DateTime<Utc>, mut items: Vec<ExpiringItem>) -> Self {
        items.sort_by(|a, b| {
            (a.expires_at, &a.id, a.kind as u8).cmp(&(b.expires_at, &b.id, b.kind as u8))
        });
        let mut counts = Counts::default();
        for item in &items {
            *match item.bucket {
                Bucket::Expired => &mut counts.expired,
                Bucket::Week => &mut counts.week,
                Bucket::Month => &mut counts.month,
            } += 1;
        }
        Self { now, counts, items }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(now: DateTime<Utc>, hours: i64) -> DateTime<Utc> {
        now + Duration::hours(hours)
    }

    #[test]
    fn buckets_and_horizon() {
        let now = Utc::now();
        assert_eq!(Bucket::of(at(now, -24 * 400), now), Some(Bucket::Expired));
        assert_eq!(Bucket::of(now, now), Some(Bucket::Expired));
        assert_eq!(Bucket::of(at(now, 1), now), Some(Bucket::Week));
        assert_eq!(Bucket::of(at(now, 24 * 7), now), Some(Bucket::Week));
        assert_eq!(Bucket::of(at(now, 24 * 7 + 1), now), Some(Bucket::Month));
        assert_eq!(Bucket::of(at(now, 24 * 30), now), Some(Bucket::Month));
        assert_eq!(Bucket::of(at(now, 24 * 30 + 1), now), None);
    }

    #[test]
    fn report_sorts_soonest_first_and_counts_each_bucket() {
        let now = Utc::now();
        let item = |id: &str, hours: i64| {
            ExpiringItem::new(
                ItemKind::ServiceToken,
                id.to_owned(),
                id.to_owned(),
                ScopeKind::Personal,
                at(now, hours),
                now,
            )
        };
        assert!(item("far", 24 * 31).is_none());
        let items = [
            item("month", 24 * 20),
            item("gone", -5),
            item("soon", 3),
            item("gone-long-ago", -24 * 90),
        ]
        .into_iter()
        .flatten()
        .collect();
        let report = ExpiryReport::new(now, items);
        let ids: Vec<&str> = report.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["gone-long-ago", "gone", "soon", "month"]);
        assert_eq!(
            report.counts,
            Counts {
                expired: 2,
                week: 1,
                month: 1
            }
        );
    }

    #[test]
    fn kind_specific_fields_are_omitted_when_unset() {
        let now = Utc::now();
        let item = ExpiringItem::new(
            ItemKind::Runner,
            "r".into(),
            "r".into(),
            ScopeKind::Space,
            at(now, 2),
            now,
        )
        .map(|i| serde_json::to_value(i).unwrap_or_default())
        .unwrap_or_default();
        assert_eq!(item["kind"], "runner");
        assert_eq!(item["bucket"], "week");
        assert_eq!(item["scope"], "space");
        for absent in ["authorization_kind", "draft", "grant_id"] {
            assert!(item.get(absent).is_none(), "{absent}");
        }
    }
}
