//! The wire shape of `GET /api/expiring` (#66) and its pure half: which bucket an expiry falls
//! in, what the horizon and the retention window drop, the counts the nav badges show. Metadata
//! only — no item carries a token, hash, credential or sealed value.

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
    /// Nothing to act on: an MCP client in `month`. Its token family lives at most 30 days and
    /// renews whenever the client signs in again, so every active one sits there (#66). Left out
    /// of the `month` badge; the SPA shows it without a warning.
    pub routine: bool,
    /// `authorization`: `token` | `app` | `delegated`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authorization_kind: Option<String>,
    /// `authorization`: whether it exists only as a never-approved space draft (its expiry is
    /// the draft's).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<bool>,
    /// `mcp_client`: the MCP grant revoking it ends the connection (`DELETE /api/grants/{id}`).
    /// Always set for that kind — a connection without a grant is not reported.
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
        let bucket = Bucket::of(expires_at, now)?;
        Some(Self {
            kind,
            id,
            name,
            scope,
            expires_at,
            bucket,
            routine: kind == ItemKind::McpClient && bucket == Bucket::Month,
            authorization_kind: None,
            draft: None,
            grant_id: None,
        })
    }
}

/// Items per bucket, every kind.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub expired: usize,
    pub week: usize,
    pub month: usize,
}

/// What the nav badges show, cumulative: `week` = expired + due within 7 days; `month` = that
/// plus due within 30 days, except [`ExpiringItem::routine`] ones.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Badge {
    pub week: usize,
    pub month: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExpiryReport {
    pub now: DateTime<Utc>,
    pub counts: Counts,
    pub badge: Badge,
    /// Soonest first.
    pub items: Vec<ExpiringItem>,
}

/// The oldest expiry still listed: an expired item stays until retention would have removed
/// it, `retention_days` (`SY_RETENTION_DAYS`) after it expired; `None` (`0`: keep forever) is no
/// bound. The report's one retention rule — the stores load expired rows unbounded.
fn expired_cutoff(now: DateTime<Utc>, retention_days: u32) -> Option<DateTime<Utc>> {
    (retention_days > 0).then(|| now - Duration::days(retention_days.into()))
}

impl ExpiryReport {
    /// Drops items that expired before [`expired_cutoff`] — except runners, which stay until
    /// revoked or deleted (nothing else ends a runner row) — then sorts and counts.
    pub fn new(now: DateTime<Utc>, mut items: Vec<ExpiringItem>, retention_days: u32) -> Self {
        if let Some(cutoff) = expired_cutoff(now, retention_days) {
            items.retain(|i| i.kind == ItemKind::Runner || i.expires_at > cutoff);
        }
        items.sort_by(|a, b| {
            (a.expires_at, &a.id, a.kind as u8, a.grant_id).cmp(&(
                b.expires_at,
                &b.id,
                b.kind as u8,
                b.grant_id,
            ))
        });
        let mut counts = Counts::default();
        let mut badge = Badge::default();
        for item in &items {
            *match item.bucket {
                Bucket::Expired => &mut counts.expired,
                Bucket::Week => &mut counts.week,
                Bucket::Month => &mut counts.month,
            } += 1;
            match item.bucket {
                Bucket::Expired | Bucket::Week => {
                    badge.week += 1;
                    badge.month += 1;
                }
                Bucket::Month if !item.routine => badge.month += 1,
                Bucket::Month => {}
            }
        }
        Self {
            now,
            counts,
            badge,
            items,
        }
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
        let report = ExpiryReport::new(now, items, 0);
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
        assert_eq!(report.badge, Badge { week: 3, month: 4 });
    }

    fn of(kind: ItemKind, id: &str, hours: i64, now: DateTime<Utc>) -> Option<ExpiringItem> {
        ExpiringItem::new(
            kind,
            id.to_owned(),
            id.to_owned(),
            ScopeKind::Personal,
            at(now, hours),
            now,
        )
    }

    #[test]
    fn the_month_badge_skips_mcp_clients_due_later_than_a_week() {
        let now = Utc::now();
        let items = [
            of(ItemKind::McpClient, "mcp-month", 24 * 20, now),
            of(ItemKind::McpClient, "mcp-week", 24 * 2, now),
            of(ItemKind::McpClient, "mcp-gone", -24, now),
            of(ItemKind::ServiceToken, "tok-month", 24 * 20, now),
        ]
        .into_iter()
        .flatten()
        .collect();
        let report = ExpiryReport::new(now, items, 30);
        assert_eq!(report.items.len(), 4, "the page lists every one");
        assert_eq!(
            report.counts,
            Counts {
                expired: 1,
                week: 1,
                month: 2
            }
        );
        assert_eq!(report.badge, Badge { week: 2, month: 3 });
        let routine: Vec<(&str, bool)> = report
            .items
            .iter()
            .map(|i| (i.id.as_str(), i.routine))
            .collect();
        assert_eq!(
            routine,
            [
                ("mcp-gone", false),
                ("mcp-week", false),
                ("mcp-month", true),
                ("tok-month", false)
            ],
            "only an MCP client in the 30-day bucket is routine"
        );
    }

    #[test]
    fn expired_items_stay_for_the_retention_window_runners_until_removed() {
        let now = Utc::now();
        assert_eq!(expired_cutoff(now, 0), None);
        assert_eq!(expired_cutoff(now, 30), Some(now - Duration::days(30)));
        let items = || {
            [
                of(ItemKind::ServiceToken, "tok-old", -24 * 31, now),
                of(ItemKind::McpClient, "mcp-old", -24 * 31, now),
                of(ItemKind::Authorization, "auth-recent", -24 * 29, now),
                of(ItemKind::Runner, "runner-ancient", -24 * 400, now),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
        };
        let ids = |r: ExpiryReport| r.items.into_iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(
            ids(ExpiryReport::new(now, items(), 30)),
            ["runner-ancient", "auth-recent"]
        );
        assert_eq!(
            ids(ExpiryReport::new(now, items(), 0)).len(),
            4,
            "0 keeps all"
        );
    }

    #[test]
    fn connections_of_one_client_order_by_grant() {
        let now = Utc::now();
        let (g1, g2) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let conn = |grant| {
            of(ItemKind::McpClient, "same", 24, now).map(|i| ExpiringItem {
                grant_id: grant,
                ..i
            })
        };
        for order in [[Some(g2), Some(g1), None], [None, Some(g1), Some(g2)]] {
            let items = order.into_iter().filter_map(conn).collect();
            let grants: Vec<_> = ExpiryReport::new(now, items, 30)
                .items
                .into_iter()
                .map(|i| i.grant_id)
                .collect();
            assert_eq!(grants, [None, Some(g1), Some(g2)]);
        }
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
        assert_eq!(item["routine"], false, "always sent");
        for absent in ["authorization_kind", "draft", "grant_id"] {
            assert!(item.get(absent).is_none(), "{absent}");
        }
    }
}
