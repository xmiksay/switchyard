//! Versions of space objects (roadmap 2c, I8; approvals.md "Verze"). Pure types: the store reads
//! and writes them, `versioning` computes over them.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::slug::Slug;

/// A versioned kind of space object. The declaration order is the dependency rank: an object
/// only ever references objects of a lower rank, so materializing in this order (and deleting in
/// the reverse) never trips a foreign key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectKind {
    ExternalApp,
    Authorization,
    Service,
    Instance,
    Skill,
    Command,
    Agent,
    Script,
    Endpoint,
}

impl ObjectKind {
    pub const ALL: [ObjectKind; 9] = [
        ObjectKind::ExternalApp,
        ObjectKind::Authorization,
        ObjectKind::Service,
        ObjectKind::Instance,
        ObjectKind::Skill,
        ObjectKind::Command,
        ObjectKind::Agent,
        ObjectKind::Script,
        ObjectKind::Endpoint,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ObjectKind::ExternalApp => "external_app",
            ObjectKind::Authorization => "authorization",
            ObjectKind::Service => "service",
            ObjectKind::Instance => "instance",
            ObjectKind::Skill => "skill",
            ObjectKind::Command => "command",
            ObjectKind::Agent => "agent",
            ObjectKind::Script => "script",
            ObjectKind::Endpoint => "endpoint",
        }
    }
}

impl fmt::Display for ObjectKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ObjectKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ObjectKind::ALL
            .into_iter()
            .find(|k| k.as_str() == s)
            .ok_or_else(|| format!("unknown object kind {s:?}"))
    }
}

/// `(kind, slug)` — how a version names an object and how content references one.
pub type ObjectKey = (ObjectKind, Slug);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionStatus {
    Pending,
    Approved,
    Superseded,
    Rejected,
    Discarded,
}

impl VersionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            VersionStatus::Pending => "pending",
            VersionStatus::Approved => "approved",
            VersionStatus::Superseded => "superseded",
            VersionStatus::Rejected => "rejected",
            VersionStatus::Discarded => "discarded",
        }
    }
}

impl FromStr for VersionStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        [
            VersionStatus::Pending,
            VersionStatus::Approved,
            VersionStatus::Superseded,
            VersionStatus::Rejected,
            VersionStatus::Discarded,
        ]
        .into_iter()
        .find(|v| v.as_str() == s)
        .ok_or_else(|| format!("unknown version status {s:?}"))
    }
}

/// How a change set was closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Approved,
    Rejected,
    Discarded,
}

impl Decision {
    pub fn as_str(self) -> &'static str {
        match self {
            Decision::Approved => "approved",
            Decision::Rejected => "rejected",
            Decision::Discarded => "discarded",
        }
    }

    /// The status the set's pending versions take.
    pub fn status(self) -> VersionStatus {
        match self {
            Decision::Approved => VersionStatus::Approved,
            Decision::Rejected => VersionStatus::Rejected,
            Decision::Discarded => VersionStatus::Discarded,
        }
    }
}

/// One version of a space object. `content` never holds a secret.
#[derive(Debug, Clone, PartialEq)]
pub struct VersionRecord {
    pub id: Uuid,
    pub object_id: Uuid,
    pub kind: ObjectKind,
    pub slug: Slug,
    pub status: VersionStatus,
    /// A tombstone: approving it deletes the object.
    pub deleted: bool,
    pub content: Value,
    pub hash: String,
    /// `None`: written by the CLI (or the author was deleted).
    pub author: Option<Uuid>,
    pub change_set: Option<Uuid>,
    /// dependency object id -> the dependency version this version was made against.
    pub pins: BTreeMap<Uuid, Uuid>,
    /// Whether a not-yet-approved secret (credential, client secret) rides with this version.
    pub has_sealed: bool,
    /// The plugin it came from (Fáze 5): outside the hash, inherited by the object's next version.
    pub plugin: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl VersionRecord {
    pub fn key(&self) -> ObjectKey {
        (self.kind, self.slug.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_round_trip_and_rank_in_dependency_order() {
        for k in ObjectKind::ALL {
            assert_eq!(k.as_str().parse::<ObjectKind>(), Ok(k));
        }
        assert!(ObjectKind::ExternalApp < ObjectKind::Authorization);
        assert!(ObjectKind::Service < ObjectKind::Instance);
        assert!(ObjectKind::Instance < ObjectKind::Script);
        assert!(ObjectKind::Script < ObjectKind::Endpoint);
    }
}
