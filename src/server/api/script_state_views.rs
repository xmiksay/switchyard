//! The wire shapes of `/api/state` (issue #81) and how a request names a partition:
//! `partition=space` (default when absent; an empty one is refused), `personal` (the caller's own — nobody names another user's) or
//! `draft:<version id>` (a pending version's layer). Resolving one checks that the caller may
//! read it ([`authz::can_read_state`]); a partition it may not is `404`, like a missing one.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::authz::{self, Denied, StateRealm};
use crate::model::{
    DraftLayer, ObjectKind, Scope, StateMode, StatePartition, StateRow, VersionStatus,
};
use crate::server::state::AppState;
use crate::store::StoreError;

use super::list_page::Listed;
use super::list_query::{Facet, ListSpec, Order};
use super::{ApiError, Caller};

/// What `partition=` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PartitionRef {
    Space,
    Personal,
    Draft(Uuid),
}

impl PartitionRef {
    pub(crate) fn parse(s: &str) -> Result<Self, ApiError> {
        match s {
            "space" => Ok(Self::Space),
            "personal" => Ok(Self::Personal),
            _ => s
                .strip_prefix("draft:")
                .and_then(|id| id.parse().ok())
                .map(Self::Draft)
                .ok_or_else(|| {
                    ApiError::BadRequest(format!(
                        "partition {s:?}: expected space, personal or draft:<version id>"
                    ))
                }),
        }
    }

    pub(crate) fn label(self) -> String {
        match self {
            Self::Space => "space".to_owned(),
            Self::Personal => "personal".to_owned(),
            Self::Draft(id) => format!("draft:{id}"),
        }
    }
}

/// A partition the caller may read: where the store finds it and what authorization sees.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Resolved {
    pub name: PartitionRef,
    pub part: StatePartition,
    pub realm: StateRealm,
    /// The caller may change it ([`authz::can_write_state`]).
    pub can_write: bool,
}

fn missing(name: PartitionRef) -> ApiError {
    ApiError::NotFound(format!("state partition {:?} not found", name.label()))
}

/// The partition `raw` names, if the caller may read it.
pub(crate) async fn resolve(
    state: &AppState,
    caller: &Caller,
    raw: Option<&str>,
) -> Result<Resolved, ApiError> {
    let name = raw.map_or(Ok(PartitionRef::Space), PartitionRef::parse)?;
    let (part, realm) = match name {
        PartitionRef::Space => (StatePartition::from(Scope::Space), StateRealm::Space),
        PartitionRef::Personal => {
            let owner = caller.principal.user_id().ok_or_else(|| missing(name))?;
            (Scope::User(owner).into(), StateRealm::Personal(owner))
        }
        PartitionRef::Draft(id) => {
            let version = state
                .stores()
                .version()
                .get(id)
                .await
                .map_err(ApiError::from_store)?
                .filter(|v| v.status == VersionStatus::Pending)
                .ok_or_else(|| missing(name))?;
            // Every read and edit through it re-checks this author under a lock (issue #84).
            let part = StatePartition {
                scope: Scope::Space,
                layer: Some(DraftLayer {
                    version: id,
                    author: version.author,
                }),
            };
            (
                part,
                StateRealm::Draft {
                    author: version.author,
                },
            )
        }
    };
    authz::can_read_state(&caller.principal, realm).map_err(|_| missing(name))?;
    Ok(Resolved {
        name,
        part,
        realm,
        can_write: authz::can_write_state(&caller.principal, realm).is_ok(),
    })
}

impl Resolved {
    /// The caller may change this partition: `404` / `403` as [`authz::can_write_state`] says.
    pub(crate) fn check_writable(&self, caller: &Caller) -> Result<(), ApiError> {
        authz::can_write_state(&caller.principal, self.realm).map_err(|d| match d {
            Denied::NotFound => missing(self.name),
            Denied::Forbidden => ApiError::Forbidden(match self.realm {
                StateRealm::Space => "the space's state is admin's to change".into(),
                _ => "a draft layer is changed by its draft's author or an admin".into(),
            }),
        })
    }
}

/// A store error of a read or edit in `r`: a draft layer decided or taken over meanwhile is the
/// partition missing.
pub(crate) fn edit_err(r: &Resolved) -> impl Fn(StoreError) -> ApiError {
    let name = r.name;
    move |e| match e {
        StoreError::NotFound | StoreError::DraftLayerGone => missing(name),
        e => ApiError::from_store(e),
    }
}

/// One key of a listing — never a value.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct StateKeyView {
    pub namespace: String,
    pub key: String,
    pub mode: &'static str,
    pub version: i64,
    pub expires_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
    /// In a draft layer: the space's entry, read through.
    pub inherited: bool,
}

impl From<StateRow> for StateKeyView {
    fn from(r: StateRow) -> Self {
        Self {
            namespace: r.namespace,
            key: r.key,
            mode: r.mode.as_str(),
            version: r.version,
            expires_at: r.expires_at,
            updated_at: r.updated_at,
            inherited: r.inherited,
        }
    }
}

/// One entry read by itself: a `value` entry carries `value`; a `hash` entry never does.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct StateEntryView {
    pub partition: String,
    /// The caller may change the entry's partition (as `GET /api/state/partitions` says).
    pub writable: bool,
    #[serde(flatten)]
    pub meta: StateKeyView,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

impl StateEntryView {
    pub(crate) fn new(name: PartitionRef, writable: bool, mut row: StateRow) -> Self {
        let value = match row.mode {
            StateMode::Value => Some(row.value.take().unwrap_or(Value::Null)),
            StateMode::Hash => None,
        };
        Self {
            partition: name.label(),
            writable,
            meta: row.into(),
            value,
        }
    }
}

/// One partition the caller may pick (`GET /api/state/partitions`).
#[derive(Debug, Clone, Serialize)]
pub(crate) struct PartitionView {
    pub partition: String,
    /// `space` | `personal` | `draft`.
    pub kind: &'static str,
    /// The live keys it holds itself (a layer: not those it reads through).
    pub keys: u64,
    pub writable: bool,
    /// A draft layer's pending version and the object it drafts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object_kind: Option<ObjectKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PartitionsView {
    /// `SY_STATE_MAX_KEYS`: the most keys one partition holds.
    pub max_keys: u64,
    pub partitions: Vec<PartitionView>,
}

impl Listed for StateKeyView {
    const SPEC: ListSpec = ListSpec {
        tags: false,
        text: true,
        // `partition` picks the rows before the filter; it is no facet of a row.
        facets: &[
            Facet::picker("partition"),
            Facet::free("namespace"),
            Facet::of("mode", &["value", "hash"]),
            Facet::of("origin", &["own", "inherited"]),
        ],
        sorts: &["namespace", "key", "updated_at", "expires_at", "version"],
        default_sort: "namespace",
        default_order: Order::Asc,
    };
    fn text(&self) -> Vec<&str> {
        vec![self.namespace.as_str(), self.key.as_str()]
    }
    fn facet(&self, key: &str) -> Vec<String> {
        match key {
            "namespace" => vec![self.namespace.clone()],
            "mode" => vec![self.mode.to_owned()],
            "origin" => vec![if self.inherited { "inherited" } else { "own" }.to_owned()],
            _ => Vec::new(),
        }
    }
    fn sort_key(&self, field: &str) -> String {
        match field {
            "key" => self.key.clone(),
            "updated_at" => self.updated_at.to_rfc3339(),
            "expires_at" => self.expires_at.map(|t| t.to_rfc3339()).unwrap_or_default(),
            // Zero-padded so text order is numeric order (versions are positive).
            "version" => format!("{:020}", self.version),
            _ => self.id(),
        }
    }
    fn sorts_last(&self, field: &str) -> bool {
        // A key that never expires is "never": after every expiry, ascending or descending.
        field == "expires_at" && self.expires_at.is_none()
    }
    fn id(&self) -> String {
        format!("{}\u{0}{}", self.namespace, self.key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partitions_parse_and_print_back() {
        let id = Uuid::new_v4();
        for p in [
            PartitionRef::Space,
            PartitionRef::Personal,
            PartitionRef::Draft(id),
        ] {
            assert_eq!(PartitionRef::parse(&p.label()).unwrap(), p);
        }
        for bad in ["", "user", "draft:", "draft:nope", "personal:x"] {
            assert!(matches!(
                PartitionRef::parse(bad),
                Err(ApiError::BadRequest(_))
            ));
        }
    }

    fn row(mode: StateMode, value: Option<Value>) -> StateRow {
        StateRow {
            namespace: "ns".into(),
            key: "k".into(),
            mode,
            value,
            version: 7,
            expires_at: None,
            updated_at: Utc::now(),
            inherited: false,
        }
    }

    #[test]
    fn a_hash_entry_never_serializes_a_value() {
        let hash = StateEntryView::new(PartitionRef::Space, true, row(StateMode::Hash, None));
        let json = serde_json::to_value(&hash).unwrap();
        assert!(json.get("value").is_none(), "{json}");
        assert_eq!(json["mode"], "hash");
        let null = StateEntryView::new(PartitionRef::Space, true, row(StateMode::Value, None));
        let json = serde_json::to_value(&null).unwrap();
        assert_eq!(
            json.get("value"),
            Some(&Value::Null),
            "a JSON null is a value"
        );
    }

    #[test]
    fn a_key_that_never_expires_sorts_last_both_ways() {
        let never: StateKeyView = row(StateMode::Value, None).into();
        let mut soon = never.clone();
        soon.key = "soon".into();
        soon.expires_at = Some(Utc::now());
        let mut later = never.clone();
        later.key = "later".into();
        later.expires_at = soon.expires_at.map(|t| t + chrono::Duration::hours(1));
        for (order, want) in [
            ("asc", ["soon", "later", "k"]),
            ("desc", ["later", "soon", "k"]),
        ] {
            let q = super::super::list_query::ListQuery::parse(
                &StateKeyView::SPEC,
                [
                    ("sort".to_owned(), "expires_at".to_owned()),
                    ("order".to_owned(), order.to_owned()),
                ],
            )
            .unwrap();
            let rows = vec![never.clone(), later.clone(), soon.clone()];
            let page = super::super::list_page::apply(&q, rows);
            let got: Vec<&str> = page.items.iter().map(|r| r.key.as_str()).collect();
            assert_eq!(got, want, "{order}");
        }
    }

    #[test]
    fn version_sorts_numerically() {
        let mut a: StateKeyView = row(StateMode::Value, None).into();
        let mut b = a.clone();
        a.version = 9;
        b.version = 10;
        assert!(a.sort_key("version") < b.sort_key("version"));
    }
}
