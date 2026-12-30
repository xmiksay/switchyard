//! The wire shapes of the Errors section (#67) and their list contracts (#64): a broken object
//! ([`StateItem`], `GET /api/errors/state`) and a failure ([`EventItem`],
//! `GET /api/errors/events`). Metadata only — a message is an error the object's own routes
//! already show (a plan's error, a trigger's `problems`, a run's `errors`, a firing's or
//! delivery's `error`), never a credential, a URL or a variable's value.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::model::{Scope, TagKind};
use crate::store::{ErrorEvent, ErrorEventKind, ErrorTarget};

use super::access::ScopeView;
use super::list_page::{Listed, scope_str};
use super::list_query::{Facet, ListSpec, Order, SCOPE};
use super::list_specs_ops::{one, time};

/// What is broken. A new source of broken state (#65's agent memory conflicts) is a kind here
/// and a source in `errors_state::collect`.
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
    /// Not connected (one refused for an old protocol included: nothing records that), or its
    /// token expired.
    Runner,
}

impl StateKind {
    pub const ALL: [&'static str; 7] = [
        "endpoint", "command", "agent", "instance", "hook", "schedule", "runner",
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
        }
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
}

impl StateCode {
    pub const ALL: [&'static str; 5] = [
        "plan_failed",
        "service_deleted",
        "trigger_problems",
        "offline",
        "token_expired",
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
        format!("{}:{}", self.kind.as_str(), self.key)
    }
}

/// The event kinds, as `kind` takes them.
pub const EVENT_KINDS: [&str; 3] = ["run", "firing", "delivery"];
/// Every failed status of any event kind, as `status` takes them.
pub const EVENT_STATUSES: [&str; 6] = [
    "failed",
    "timed_out",
    "interrupted",
    "expired",
    "refused",
    "missed",
];

pub const EVENTS_SPEC: ListSpec = ListSpec {
    tags: false,
    text: true,
    facets: &[
        Facet::of("kind", &EVENT_KINDS),
        SCOPE,
        Facet::of("status", &EVENT_STATUSES),
        Facet::of("target", &ErrorTarget::NAMES),
    ],
    sorts: &["at"],
    default_sort: "at",
    default_order: Order::Desc,
};

pub fn event_kind(s: &str) -> Option<ErrorEventKind> {
    match s {
        "run" => Some(ErrorEventKind::Run),
        "firing" => Some(ErrorEventKind::Firing),
        "delivery" => Some(ErrorEventKind::Delivery),
        _ => None,
    }
}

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
            ErrorEventKind::Run => first_error(&e.status, e.errors.as_ref()),
            ErrorEventKind::Firing | ErrorEventKind::Delivery => (None, e.error),
        };
        Self {
            kind: EVENT_KINDS[e.kind as usize],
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

/// The `(kind, message)` that explains a run: `runs.errors` is a per-item array
/// (`{index, name, error: {kind, message}}`) with a run-level entry (`{kind, message}`, a
/// cancel, the watchdog, a runner's verdict) appended, or one object (a lost runner). A run
/// that timed out, was interrupted or expired ended for that run-level cause, so it is the last
/// entry without an `index`; any other run's first error.
fn first_error(status: &str, errors: Option<&Value>) -> (Option<String>, Option<String>) {
    let run_level = matches!(status, "timed_out" | "interrupted" | "expired");
    let first = match errors {
        Some(Value::Array(list)) => run_level
            .then(|| list.iter().rev().find(|e| e.get("index").is_none()))
            .flatten()
            .or_else(|| list.first()),
        Some(v @ Value::Object(_)) => Some(v),
        _ => None,
    };
    let Some(first) = first else {
        return (None, None);
    };
    let err = first
        .get("error")
        .filter(|e| e.is_object())
        .unwrap_or(first);
    let text = |k: &str| err.get(k).and_then(Value::as_str).map(str::to_owned);
    (text("kind"), text("message"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_runs_first_error_in_each_shape() {
        let item = json!([{"index": 0, "name": "a",
            "error": {"kind": "http_status", "message": "upstream 500", "status": 500}}]);
        assert_eq!(
            first_error("failed", Some(&item)),
            (Some("http_status".into()), Some("upstream 500".into()))
        );
        let run_level = json!([{"kind": "missing_var", "message": "missing_var: X"}]);
        assert_eq!(
            first_error("failed", Some(&run_level)),
            (Some("missing_var".into()), Some("missing_var: X".into()))
        );
        let object = json!({"kind": "runner_lost", "message": "gone"});
        assert_eq!(
            first_error("failed", Some(&object)).0.as_deref(),
            Some("runner_lost")
        );
        let no_kind = json!([{"kind": null, "message": "exit 1"}]);
        assert_eq!(
            first_error("failed", Some(&no_kind)),
            (None, Some("exit 1".into()))
        );
        assert_eq!(first_error("failed", None), (None, None));
        assert_eq!(first_error("failed", Some(&json!([]))), (None, None));
    }

    #[test]
    fn a_run_level_cause_explains_a_run_that_did_not_finish() {
        let errors = json!([
            {"index": 0, "name": "a", "error": {"kind": "http_status", "message": "upstream 500"}},
            {"kind": "timeout", "message": "run exceeded its deadline"}
        ]);
        for status in ["timed_out", "interrupted", "expired"] {
            assert_eq!(
                first_error(status, Some(&errors)).0.as_deref(),
                Some("timeout"),
                "{status}"
            );
        }
        assert_eq!(
            first_error("failed", Some(&errors)).0.as_deref(),
            Some("http_status")
        );
        // No run-level entry: the first item's error still explains it.
        let items = json!([{"index": 0, "name": "a", "error": {"kind": "http_status"}}]);
        assert_eq!(
            first_error("timed_out", Some(&items)).0.as_deref(),
            Some("http_status")
        );
    }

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
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(json!(k), json!(StateKind::ALL[i]));
            assert_eq!(
                k.target().as_str(),
                k.as_str(),
                "a state kind is its badge kind"
            );
        }
        for c in [
            StateCode::PlanFailed,
            StateCode::ServiceDeleted,
            StateCode::TriggerProblems,
            StateCode::Offline,
            StateCode::TokenExpired,
        ] {
            assert_eq!(json!(c), json!(c.as_str()));
        }
        for k in EVENT_KINDS {
            assert_eq!(EVENT_KINDS[event_kind(k).map_or(9, |k| k as usize)], k);
        }
    }
}
