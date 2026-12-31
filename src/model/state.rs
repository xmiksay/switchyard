//! The script state store's domain types (design §5, *Stav*): a key-value store partitioned by
//! owner, keyed by `(namespace, key)`, with an optional TTL, a monotonically increasing version
//! per entry for compare-and-swap, and two modes — `value` (readable JSON) and `hash` (an argon2id
//! hash that can only be written and compared, never read back).

use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

use super::{ObjectKind, Scope, Slug};

/// Where a state operation lands: a scope's state, or — for a draft run (roadmap 2c, design §5)
/// — the draft layer of a pending version over the space's state. A layer reads through to the
/// scope's live entries and keeps its own writes and deletions (tombstones) to itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatePartition {
    pub scope: Scope,
    pub layer: Option<DraftLayer>,
}

impl From<Scope> for StatePartition {
    fn from(scope: Scope) -> Self {
        Self { scope, layer: None }
    }
}

impl StatePartition {
    /// The pending version whose layer this is (`state_entries.layer`), if any.
    pub fn layer_id(&self) -> Option<Uuid> {
        self.layer.map(|l| l.version)
    }
}

/// A draft layer as one operation reaches it: the pending version and the author the operation
/// was authorized for — a draft run's author when it started, or the author `/api/state` saw
/// (`None`: a CLI-authored draft). Every operation on the layer re-checks both under a lock
/// (`store::state_layers`), so a draft decided or taken over by another author meanwhile
/// (issue #84) refuses it instead of handing one author's state to the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DraftLayer {
    pub version: Uuid,
    pub author: Option<Uuid>,
}

/// The refusal kind of a draft run's state operation once its layer is no longer its own.
pub const DRAFT_LAYER_GONE: &str = "draft_layer_gone";
/// Its message: the draft was decided, or another author took it over (issue #84).
pub const DRAFT_LAYER_GONE_MESSAGE: &str = "the draft's state layer is gone: the draft was \
     decided, or another author took it over since this run started";

/// How an entry is stored. Serialized as the `state_entries.mode` column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateMode {
    Value,
    Hash,
}

impl StateMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Value => "value",
            Self::Hash => "hash",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "value" => Some(Self::Value),
            "hash" => Some(Self::Hash),
            _ => None,
        }
    }
}

/// A live (unexpired) entry. `value` is `None` exactly when `mode` is [`StateMode::Hash`] — the
/// store never hands a hash back, not even to the layer above it.
#[derive(Debug, Clone, PartialEq)]
pub struct StateEntry {
    pub mode: StateMode,
    pub value: Option<Value>,
    pub version: i64,
}

/// What a write stores. `Hash` carries the plaintext; the store hashes it before it touches the
/// database, and its `Debug` never prints it.
#[derive(Clone, PartialEq)]
pub enum StateWrite {
    Value(Value),
    Hash(String),
}

impl std::fmt::Debug for StateWrite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Value(v) => f.debug_tuple("Value").field(v).finish(),
            Self::Hash(_) => f.write_str("Hash(***)"),
        }
    }
}

impl StateWrite {
    pub fn mode(&self) -> StateMode {
        match self {
            Self::Value(_) => StateMode::Value,
            Self::Hash(_) => StateMode::Hash,
        }
    }
}

/// The expiry a write gives an entry: a new one (`Set(None)`: none), or — a person's write
/// without `ttl_ms` (issue #81) — the one the entry has, read under the write's lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateTtl {
    Keep,
    Set(Option<i64>),
}

/// The result of a `set` or `cas`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateWriteOutcome {
    /// Written; carries the entry's new version.
    Written(i64),
    /// `cas` only: the entry's version did not match `expected_version` (or, for `0`, the key
    /// already exists).
    VersionMismatch,
    /// Creating the key would exceed `SY_STATE_MAX_KEYS` for this owner.
    KeyLimit,
}

/// The result of a person's deletion (issue #81).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateDeleteOutcome {
    /// A live entry was removed (in a draft layer: hidden).
    Deleted,
    /// No live entry under that key.
    Missing,
    /// The live entry's version did not match `expected_version` (`0`: the key exists).
    VersionMismatch,
}

/// The result of a `compare`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateCompareOutcome {
    Match,
    NoMatch,
    /// No live entry under that key.
    Missing,
    /// The entry is a readable `value`, not a `hash`.
    NotHash,
}

/// Operator-configured ceilings (`SY_STATE_*`). `max_keys` counts live keys per scope;
/// `max_compares` counts argon2id operations per run — `state_compare` and hash-mode
/// `state_set`/`state_cas` — on top of the run's call budget, because each one costs a KDF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateLimits {
    pub max_value_bytes: usize,
    pub max_keys: u64,
    pub max_compares: u32,
}

impl Default for StateLimits {
    fn default() -> Self {
        Self {
            max_value_bytes: 64 * 1024,
            max_keys: 10_000,
            max_compares: 10,
        }
    }
}

/// One entry as a person browsing state sees it (issue #81): its address, metadata and — only
/// for a `value` entry read by itself — its value. A `hash` entry's `value` is always `None`.
#[derive(Debug, Clone, PartialEq)]
pub struct StateRow {
    pub namespace: String,
    pub key: String,
    pub mode: StateMode,
    pub value: Option<Value>,
    pub version: i64,
    pub expires_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
    /// In a draft layer: the entry is the scope's, read through (the layer holds no row of its
    /// own for it). Always `false` outside a layer.
    pub inherited: bool,
}

/// What a person did to an entry — the `op` of its audit row (`state_changes`, m0024).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateChangeOp {
    Set,
    Delete,
    Ttl,
}

impl StateChangeOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Set => "set",
            Self::Delete => "delete",
            Self::Ttl => "ttl",
        }
    }
}

/// A pending version's draft layer as `GET /api/state/partitions` lists it (issue #81).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateLayer {
    pub version_id: Uuid,
    pub kind: ObjectKind,
    pub slug: Slug,
    /// `None`: drafted by the CLI (or the author was deleted).
    pub author: Option<Uuid>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_write_never_debug_prints_its_plaintext() {
        let shown = format!("{:?}", StateWrite::Hash("s3cret-pin-4711".into()));
        assert_eq!(shown, "Hash(***)");
        let value = format!("{:?}", StateWrite::Value(Value::from(1)));
        assert!(value.contains('1'), "a value is no secret: {value}");
    }
}
