//! An installed plugin (roadmap Fáze 5, docs/plugins.md). Not versioned, like a hook: `admin`
//! changes it at once; the objects it brings are versioned and approved like any other.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::Slug;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginStatus {
    Installed,
    /// Its tombstones wait for approval; the row goes once nothing points at it.
    Uninstalling,
}

impl PluginStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            PluginStatus::Installed => "installed",
            PluginStatus::Uninstalling => "uninstalling",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "installed" => Some(PluginStatus::Installed),
            "uninstalling" => Some(PluginStatus::Uninstalling),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PluginRecord {
    pub id: Uuid,
    pub slug: Slug,
    pub version: String,
    /// The manifest YAML it was last applied from.
    pub manifest: String,
    /// Non-secret parameters (a `base_url`).
    pub params: BTreeMap<String, String>,
    pub status: PluginStatus,
    pub updated_by: Option<Uuid>,
    pub installed_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
