//! What each operational list filters, searches and sorts by (issue #64) — triggers, runners,
//! tokens and variables (plugins, tags, MCP grants and change sets: `list_specs_meta`) — the
//! facets and text of the SPA's #53 views, so their URL keys keep working with server paging.

use chrono::{DateTime, Utc};

use crate::model::{Preset, ScopeKind};

use super::hooks::HookView;
use super::list_page::{Listed, or_none, scope_sort, scope_str};
use super::list_query::{Facet, ListSpec, Order, SCOPE};
use super::runners::RunnerView;
use super::schedules::ScheduleView;
use super::tokens::TokenView;
use super::triggers::TriggerHead;
use super::vars::VarView;

const TRIGGER_STATE: Facet = Facet::of("state", &["enabled", "disabled", "broken"]);

pub(super) fn time(t: Option<DateTime<Utc>>) -> String {
    t.map(|t| t.to_rfc3339()).unwrap_or_default()
}

fn opt(s: &Option<String>) -> &str {
    s.as_deref().unwrap_or_default()
}

pub(super) fn one(s: &str) -> Vec<String> {
    vec![s.to_owned()]
}

/// The SPA's `triggerState`.
fn trigger_state(h: &TriggerHead) -> Vec<String> {
    one(if h.broken {
        "broken"
    } else if h.enabled {
        "enabled"
    } else {
        "disabled"
    })
}

fn trigger_sort(h: &TriggerHead, field: &str) -> Option<String> {
    match field {
        "created_at" => Some(h.created_at.clone()),
        "updated_at" => Some(h.updated_at.clone()),
        _ => None,
    }
}

impl Listed for HookView {
    const SPEC: ListSpec = ListSpec {
        tags: true,
        text: true,
        facets: &[TRIGGER_STATE, Facet::of("verify", &["hmac", "token"])],
        sorts: &["slug", "created_at", "updated_at"],
        default_sort: "slug",
        default_order: Order::Asc,
    };
    fn text(&self) -> Vec<&str> {
        let h = &self.head;
        vec![h.slug.as_str(), opt(&h.script), opt(&h.description)]
    }
    fn facet(&self, key: &str) -> Vec<String> {
        match key {
            "state" => trigger_state(&self.head),
            "verify" => one(match self.verify.preset {
                Preset::Hmac(_) => "hmac",
                Preset::Token(_) => "token",
            }),
            _ => Vec::new(),
        }
    }
    fn sort_key(&self, field: &str) -> String {
        trigger_sort(&self.head, field).unwrap_or_else(|| self.head.slug.clone())
    }
    fn id(&self) -> String {
        self.head.slug.clone()
    }
}

impl Listed for ScheduleView {
    const SPEC: ListSpec = ListSpec {
        tags: true,
        text: true,
        facets: &[TRIGGER_STATE, Facet::free("timezone")],
        sorts: &["slug", "next_run_at", "created_at", "updated_at"],
        default_sort: "slug",
        default_order: Order::Asc,
    };
    fn text(&self) -> Vec<&str> {
        let h = &self.head;
        vec![
            h.slug.as_str(),
            opt(&h.script),
            opt(&h.description),
            self.cron.as_str(),
        ]
    }
    fn facet(&self, key: &str) -> Vec<String> {
        match key {
            "state" => trigger_state(&self.head),
            "timezone" => or_none(Some(self.timezone.as_str())),
            _ => Vec::new(),
        }
    }
    fn sort_key(&self, field: &str) -> String {
        match field {
            "next_run_at" => opt(&self.next_run_at).to_owned(),
            _ => trigger_sort(&self.head, field).unwrap_or_else(|| self.head.slug.clone()),
        }
    }
    fn id(&self) -> String {
        self.head.slug.clone()
    }
}

impl Listed for RunnerView {
    const SPEC: ListSpec = ListSpec {
        tags: true,
        text: true,
        facets: &[
            SCOPE,
            Facet::of("kind", &["daemon", "k8s"]),
            Facet::of("state", &["online", "offline", "revoked"]),
        ],
        sorts: &["name", "scope", "last_seen_at"],
        default_sort: "scope",
        default_order: Order::Asc,
    };
    fn text(&self) -> Vec<&str> {
        let mut t = vec![self.name.as_str(), opt(&self.hostname)];
        t.extend(self.labels.iter().map(String::as_str));
        t
    }
    fn facet(&self, key: &str) -> Vec<String> {
        match key {
            "scope" => one(scope_str(self.scope)),
            "kind" => one(self.kind),
            "state" => one(if self.revoked {
                "revoked"
            } else if self.online {
                "online"
            } else {
                "offline"
            }),
            _ => Vec::new(),
        }
    }
    fn sort_key(&self, field: &str) -> String {
        match field {
            "name" => self.name.clone(),
            "last_seen_at" => time(self.last_seen_at),
            // Each scope's runners by name, as the store lists them.
            _ => format!(
                "{}\u{0}{}",
                scope_sort(self.scope, self.owner_id),
                self.name
            ),
        }
    }
    fn id(&self) -> String {
        self.id.to_string()
    }
}

impl Listed for TokenView {
    const SPEC: ListSpec = ListSpec {
        tags: true,
        text: true,
        facets: &[
            SCOPE,
            Facet::of("state", &["live", "expired", "revoked"]),
            Facet::of("reach", &["control plane", "tools only"]),
        ],
        sorts: &["label", "created_at", "expires_at", "last_used_at"],
        default_sort: "created_at",
        default_order: Order::Desc,
    };
    fn text(&self) -> Vec<&str> {
        let mut t = vec![self.label.as_str(), self.token_prefix.as_str()];
        t.extend(self.endpoints.iter().map(String::as_str));
        t
    }
    fn facet(&self, key: &str) -> Vec<String> {
        match key {
            "scope" => one(self.scope),
            "state" => one(if self.revoked_at.is_some() {
                "revoked"
            } else if self
                .expires_at
                .as_deref()
                .and_then(|e| DateTime::parse_from_rfc3339(e).ok())
                .is_some_and(|e| e <= Utc::now())
            {
                "expired"
            } else {
                "live"
            }),
            "reach" => one(if self.control_plane {
                "control plane"
            } else {
                "tools only"
            }),
            _ => Vec::new(),
        }
    }
    fn sort_key(&self, field: &str) -> String {
        match field {
            "label" => self.label.clone(),
            "expires_at" => opt(&self.expires_at).to_owned(),
            "last_used_at" => opt(&self.last_used_at).to_owned(),
            _ => self.created_at.clone(),
        }
    }
    fn id(&self) -> String {
        self.id.to_string()
    }
}

impl Listed for VarView {
    const SPEC: ListSpec = ListSpec {
        tags: true,
        text: true,
        facets: &[SCOPE],
        sorts: &["name", "scope", "updated_at"],
        default_sort: "scope",
        default_order: Order::Asc,
    };
    fn text(&self) -> Vec<&str> {
        vec![self.name.as_str()]
    }
    fn facet(&self, key: &str) -> Vec<String> {
        match key {
            "scope" => one(scope_str(self.scope)),
            _ => Vec::new(),
        }
    }
    fn sort_key(&self, field: &str) -> String {
        match field {
            "name" => self.name.clone(),
            "updated_at" => self.updated_at.to_rfc3339(),
            _ => self.id(),
        }
    }
    /// A name is unique within its scope; the caller sees one personal scope (its own).
    fn id(&self) -> String {
        let rank = if self.scope == ScopeKind::Space { 0 } else { 1 };
        format!("{rank}\u{0}{}", self.name)
    }
}
