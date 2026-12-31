//! The wire shapes of the Errors section (#67) and their list contracts (#64): a broken object
//! ([`StateItem`], `GET /api/errors/state`) and a failure ([`EventItem`],
//! `GET /api/errors/events`). Metadata only — a message is an error the object's own routes
//! already show (a plan's error, a trigger's `problems`, a run's `errors`, a firing's or
//! delivery's `error`), never a credential, a URL or a variable's value.

use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::model::{Scope, TagKind};
use crate::store::{ErrorEvent, ErrorEventKind, ErrorTarget, FAILED_STATUSES};

use super::access::ScopeView;
use super::list_page::{Listed, scope_str};
use super::list_query::{Facet, ListSpec, Order, SCOPE};
use super::list_specs_ops::{one, time};

/// What is broken. A new source of broken state is a kind here and a source in
/// `errors_state::collect`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StateKind {
    /// Fails to plan: not a tool anywhere (`GET /api/endpoints/{slug}/plan` names the error).
    Endpoint,
    /// Fails to plan as a package (its setup instances).
    Command,
    /// Fails to plan as a package (what it reaches).
    Agent,
    /// Its service was deleted (`broken`).
    Instance,
    /// Enabled, with stored `problems`: every delivery is refused.
    Hook,
    /// Enabled, with stored `problems`: every firing is refused.
    Schedule,
    /// Not connected, its `hello` refused for its protocol, or its token expired.
    Runner,
    /// Breaks a pack rule (`versioning::problems`), like the four below.
    Script,
    Service,
    ApiCall,
    Skill,
    /// A memory file of an agent merged from concurrent runs (issue #65): one item per file,
    /// counted on the agent's badge.
    AgentMemory,
}

impl StateKind {
    pub const ALL: [&'static str; 12] = [
        "endpoint",
        "command",
        "agent",
        "instance",
        "hook",
        "schedule",
        "runner",
        "script",
        "service",
        "api_call",
        "skill",
        "agent_memory",
    ];

    pub fn as_str(self) -> &'static str {
        Self::ALL[self as usize]
    }

    /// The badge kind it counts on (`GET /api/errors/count`).
    pub fn target(self) -> ErrorTarget {
        match self {
            Self::Endpoint => ErrorTarget::Endpoint,
            Self::Command => ErrorTarget::Command,
            Self::Agent => ErrorTarget::Agent,
            Self::Instance => ErrorTarget::Instance,
            Self::Hook => ErrorTarget::Hook,
            Self::Schedule => ErrorTarget::Schedule,
            Self::Runner => ErrorTarget::Runner,
            Self::Script => ErrorTarget::Script,
            Self::Service => ErrorTarget::Service,
            Self::ApiCall => ErrorTarget::ApiCall,
            Self::Skill => ErrorTarget::Skill,
            Self::AgentMemory => ErrorTarget::Agent,
        }
    }

    /// The tag kind whose `object_tags` key [`StateItem::key`] is.
    pub fn tag_kind(self) -> TagKind {
        match self {
            Self::Endpoint => TagKind::Endpoint,
            Self::Command => TagKind::Command,
            Self::Agent => TagKind::Agent,
            Self::Instance => TagKind::Instance,
            Self::Hook => TagKind::Hook,
            Self::Schedule => TagKind::Schedule,
            Self::Runner => TagKind::Runner,
            Self::Script => TagKind::Script,
            Self::Service => TagKind::Service,
            Self::ApiCall => TagKind::ApiCall,
            Self::Skill => TagKind::Skill,
            Self::AgentMemory => TagKind::Agent,
        }
    }

    /// The kind of a definition `versioning::problems` names; `None` for one the Errors section
    /// has no kind for.
    pub fn of_definition(kind: TagKind) -> Option<Self> {
        Some(match kind {
            TagKind::Endpoint => Self::Endpoint,
            TagKind::Command => Self::Command,
            TagKind::Agent => Self::Agent,
            TagKind::Instance => Self::Instance,
            TagKind::Script => Self::Script,
            TagKind::Service => Self::Service,
            TagKind::ApiCall => Self::ApiCall,
            TagKind::Skill => Self::Skill,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StateCode {
    PlanFailed,
    ServiceDeleted,
    TriggerProblems,
    Offline,
    /// A runner whose token expired: it cannot connect until it gets a new one.
    TokenExpired,
    /// A definition that breaks a pack rule (what a save would refuse it for, #88).
    PackRule,
    /// A runner whose last `hello` was refused for its protocol (#88).
    ProtocolRefused,
    /// A definition the store failed on while it was checked (#88): skipped, checked again by the
    /// next request.
    CheckFailed,
    /// A memory file holding merge markers of concurrent runs (issue #65).
    MemoryConflict,
}

impl StateCode {
    pub const ALL: [&'static str; 9] = [
        "plan_failed",
        "service_deleted",
        "trigger_problems",
        "offline",
        "token_expired",
        "pack_rule",
        "protocol_refused",
        "check_failed",
        "memory_conflict",
    ];

    pub fn as_str(self) -> &'static str {
        Self::ALL[self as usize]
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StateItem {
    pub kind: StateKind,
    #[serde(flatten)]
    pub scope: ScopeView,
    /// What the object's routes take: a slug, a runner's id.
    pub key: String,
    /// A slug, a runner's name.
    pub name: String,
    pub code: StateCode,
    pub message: String,
    /// Since when, where known (a runner's last contact, or its creation if it never connected).
    pub since: Option<DateTime<Utc>>,
}

impl StateItem {
    pub fn new(
        kind: StateKind,
        scope: Scope,
        key: String,
        name: String,
        code: StateCode,
        message: String,
    ) -> Self {
        Self {
            kind,
            scope: scope.into(),
            key,
            name,
            code,
            message,
            since: None,
        }
    }
}

impl Listed for StateItem {
    const SPEC: ListSpec = ListSpec {
        tags: true,
        text: true,
        facets: &[
            Facet::of("kind", &StateKind::ALL),
            SCOPE,
            Facet::of("code", &StateCode::ALL),
            // The badge kind it counts on, like the events' `target`: a nav badge links here.
            Facet::of("target", &ErrorTarget::NAMES),
        ],
        sorts: &["kind", "name", "since"],
        default_sort: "kind",
        default_order: Order::Asc,
    };
    fn text(&self) -> Vec<&str> {
        vec![
            self.kind.as_str(),
            self.name.as_str(),
            self.code.as_str(),
            self.message.as_str(),
        ]
    }
    fn facet(&self, key: &str) -> Vec<String> {
        match key {
            "kind" => one(self.kind.as_str()),
            "scope" => one(scope_str(self.scope.scope)),
            "code" => one(self.code.as_str()),
            "target" => one(self.kind.target().as_str()),
            _ => Vec::new(),
        }
    }
    fn sort_key(&self, field: &str) -> String {
        match field {
            "name" => self.name.clone(),
            "since" => time(self.since),
            _ => format!("{}\u{0}{}", self.kind as u8, self.name),
        }
    }
    fn id(&self) -> String {
        // An object may both fail to plan and break a pack rule: listed once for each, so the
        // code is part of the id; an agent's memory once per file (its name).
        match self.kind {
            StateKind::AgentMemory => format!("{}:{}", self.kind.as_str(), self.name),
            _ => format!("{}:{}:{}", self.kind.as_str(), self.key, self.code.as_str()),
        }
    }
}

pub const EVENTS_SPEC: ListSpec = ListSpec {
    tags: false,
    text: true,
    facets: &[
        Facet::of("kind", &ErrorEventKind::NAMES),
        SCOPE,
        Facet::of("status", &FAILED_STATUSES),
        Facet::of("target", &ErrorTarget::NAMES),
    ],
    sorts: &["at"],
    default_sort: "at",
    default_order: Order::Desc,
};

#[derive(Debug, Clone, Serialize)]
pub struct EventItem {
    /// `run` | `firing` | `delivery`.
    pub kind: &'static str,
    /// The run's, firing's or delivery's id.
    pub id: Uuid,
    pub at: DateTime<Utc>,
    #[serde(flatten)]
    pub scope: ScopeView,
    pub status: String,
    /// A run's target slug, a firing's schedule slug, a delivery's hook slug.
    pub subject: String,
    /// The run's own error kind (`missing_var`, `http_status`, `timeout`, …); `None` when it
    /// recorded none.
    pub code: Option<String>,
    pub message: Option<String>,
    /// The run itself, or the run a firing or delivery started.
    pub run_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint_slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_run_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_type: Option<String>,
}

impl From<ErrorEvent> for EventItem {
    fn from(e: ErrorEvent) -> Self {
        let (code, message) = match e.kind {
            ErrorEventKind::Run => super::errors_cause::first_error(e.errors.as_ref()),
            ErrorEventKind::Firing | ErrorEventKind::Delivery => (None, e.error),
        };
        Self {
            kind: e.kind.as_str(),
            id: e.id,
            at: e.at,
            scope: e.scope.into(),
            status: e.status,
            subject: e.subject,
            code,
            message,
            run_id: e.run_id,
            endpoint_slug: e.endpoint_slug,
            target_kind: e.target_kind,
            tool_name: e.tool_name,
            channel: e.channel,
            parent_run_id: e.parent_run_id,
            event_type: e.event_type,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn enum_names_match_their_wire_values() {
        for (i, k) in [
            StateKind::Endpoint,
            StateKind::Command,
            StateKind::Agent,
            StateKind::Instance,
            StateKind::Hook,
            StateKind::Schedule,
            StateKind::Runner,
            StateKind::Script,
            StateKind::Service,
            StateKind::ApiCall,
            StateKind::Skill,
            StateKind::AgentMemory,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(json!(k), json!(StateKind::ALL[i]));
            let badge = match k {
                // A memory conflict counts on its agent's badge (issue #65).
                StateKind::AgentMemory => "agent",
                _ => k.as_str(),
            };
            assert_eq!(k.target().as_str(), badge, "a state kind's badge kind");
        }
        for c in [
            StateCode::PlanFailed,
            StateCode::ServiceDeleted,
            StateCode::TriggerProblems,
            StateCode::Offline,
            StateCode::TokenExpired,
            StateCode::PackRule,
            StateCode::ProtocolRefused,
            StateCode::CheckFailed,
            StateCode::MemoryConflict,
        ] {
            assert_eq!(json!(c), json!(c.as_str()));
        }
    }
}
