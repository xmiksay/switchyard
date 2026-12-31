//! The run's side of `state_get` / `state_set` / `state_delete` / `state_compare` / `state_cas`
//! (design §5, *Stav*). The VM thread sends a fully marshalled [`StateOp`]; this module validates
//! it against the operator's [`StateLimits`], charges the run's budgets and calls
//! [`StateStore`].
//!
//! - **Partitioning:** every operation is scoped to [`StateAccess::scope`] — the owner of the
//!   endpoint plan the script runs on — and, in a draft run, to its layer. A script has no way to
//!   name another owner or layer.
//! - **Budgets (I6):** every operation reserves one call from the run's call budget, exactly as
//!   one upstream request does; every argon2id operation — a `state_compare`, or a `hash`-mode
//!   `state_set` / `state_cas` — additionally counts against `SY_STATE_MAX_COMPARES` per run,
//!   because the KDF is far more expensive than the call it rides on. A wall-clock
//!   deadline already in the past terminates the script instead of answering.
//! - **Errors** are the same tagged `{kind, message}` object `api()` uses, so a script handles
//!   both with one idiom. A draft run whose draft was decided or taken over by another author
//!   since it started gets `draft_layer_gone` for every further state operation (issue #84).

use crate::model::Scope;
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::model::{StateCompareOutcome, StateLimits, StateMode, StateWrite, StateWriteOutcome};
use crate::runtime::budget::BudgetMeter;
use crate::runtime::error_object::refusal;
use crate::store::StateStore;

use super::bridge::BridgeReply;

/// Longest namespace or key, in bytes.
pub const MAX_NAME_BYTES: usize = 256;
/// Longest accepted `ttl`, 100 years. Postgres' `interval` overflows well before `i64::MAX` ms, so
/// an unbounded TTL would surface as an internal DB error instead of a script input error.
pub const MAX_TTL_MS: i64 = 100 * 365 * 24 * 60 * 60 * 1000;

/// What a run needs to reach its owner's state. `None` on a [`super::ScriptHost`] means the run
/// has no database behind it (unit tests); every `state_*` call then fails with
/// `state_unavailable`.
#[derive(Clone)]
pub struct StateAccess {
    pub store: StateStore,
    pub scope: Scope,
    /// A draft run's state layer (roadmap 2c): reads fall through to `scope`'s state, writes and
    /// deletions stay in the layer — while the layer is still its author's (issue #84).
    pub layer: Option<crate::model::DraftLayer>,
    pub limits: StateLimits,
}

/// Write options shared by `state_set` and `state_cas`.
#[derive(Debug, Clone, PartialEq)]
pub struct WriteOpts {
    pub ttl_ms: Option<i64>,
    pub mode: StateMode,
}

/// A script's or a person's state operation. Its `Debug` is hand-written: a `hash`-mode value and
/// a `state_compare` candidate are plaintext secrets, so no value is ever printed.
#[derive(Clone, PartialEq)]
pub enum StateOp {
    Get {
        ns: String,
        key: String,
    },
    Set {
        ns: String,
        key: String,
        value: Value,
        opts: WriteOpts,
    },
    Delete {
        ns: String,
        key: String,
    },
    Compare {
        ns: String,
        key: String,
        candidate: String,
    },
    Cas {
        ns: String,
        key: String,
        expected: i64,
        value: Value,
        opts: WriteOpts,
    },
}

impl std::fmt::Debug for StateOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const HIDDEN: &str = "***";
        match self {
            Self::Get { ns, key } => f
                .debug_struct("Get")
                .field("ns", ns)
                .field("key", key)
                .finish(),
            Self::Delete { ns, key } => f
                .debug_struct("Delete")
                .field("ns", ns)
                .field("key", key)
                .finish(),
            Self::Set { ns, key, opts, .. } => f
                .debug_struct("Set")
                .field("ns", ns)
                .field("key", key)
                .field("value", &HIDDEN)
                .field("opts", opts)
                .finish(),
            Self::Compare { ns, key, .. } => f
                .debug_struct("Compare")
                .field("ns", ns)
                .field("key", key)
                .field("candidate", &HIDDEN)
                .finish(),
            Self::Cas {
                ns,
                key,
                expected,
                opts,
                ..
            } => f
                .debug_struct("Cas")
                .field("ns", ns)
                .field("key", key)
                .field("expected", expected)
                .field("value", &HIDDEN)
                .field("opts", opts)
                .finish(),
        }
    }
}

pub struct StateCall {
    pub op: StateOp,
    pub reply: oneshot::Sender<BridgeReply>,
}

/// Per-run state servicing: the access handle, the run's budget meter and its argon2id counter.
pub struct StateHost<'a> {
    access: Option<&'a StateAccess>,
    meter: &'a BudgetMeter,
    argon2_ops: AtomicU32,
}

impl<'a> StateHost<'a> {
    pub fn new(access: Option<&'a StateAccess>, meter: &'a BudgetMeter) -> Self {
        Self {
            access,
            meter,
            argon2_ops: AtomicU32::new(0),
        }
    }

    pub async fn service(&self, op: StateOp) -> BridgeReply {
        if self.meter.remaining_time().is_err() {
            return BridgeReply::Terminated("budget exceeded: wall_clock".to_owned());
        }
        match self.run(op).await {
            Ok(value) => BridgeReply::Value(value),
            Err(error) => BridgeReply::Refused(error),
        }
    }

    async fn run(&self, op: StateOp) -> Result<Value, Value> {
        let access = self
            .access
            .ok_or_else(|| refusal("state_unavailable", "this run has no state store"))?;
        validate(&op, &access.limits)?;
        self.meter.reserve_calls(1).map_err(|trip| {
            refusal(
                "budget_exceeded",
                &format!("budget exceeded: {}", trip.axis.as_str()),
            )
        })?;

        if needs_argon2(&op) {
            let max = access.limits.max_compares;
            if self.argon2_ops.fetch_add(1, Ordering::Relaxed) >= max {
                return Err(refusal(
                    "compare_limit",
                    &format!(
                        "state_compare and hash-mode writes are limited to {max} per run \
                         (SY_STATE_MAX_COMPARES)"
                    ),
                ));
            }
        }

        let store = &access.store;
        let owner = crate::model::StatePartition {
            scope: access.scope,
            layer: access.layer,
        };
        let max_keys = access.limits.max_keys;
        match op {
            StateOp::Get { ns, key } => {
                match store.get(owner, &ns, &key).await.map_err(internal)? {
                    None => Ok(Value::Null),
                    Some(entry) if entry.mode == StateMode::Hash => Err(refusal(
                        "hash_not_readable",
                        &format!("state {ns:?}/{key:?} is a hash entry; use state_compare"),
                    )),
                    Some(entry) => Ok(json!({
                        "value": entry.value.unwrap_or(Value::Null),
                        "version": entry.version,
                    })),
                }
            }
            StateOp::Set {
                ns,
                key,
                value,
                opts,
            } => {
                let write = to_write(value, opts.mode)?;
                let outcome = store
                    .set(owner, &ns, &key, write, opts.ttl_ms, max_keys)
                    .await
                    .map_err(internal)?;
                match outcome {
                    StateWriteOutcome::Written(v) => Ok(json!(v)),
                    StateWriteOutcome::KeyLimit => Err(key_limit(max_keys)),
                    StateWriteOutcome::VersionMismatch => Err(refusal(
                        "internal",
                        "unconditional write reported a version mismatch",
                    )),
                }
            }
            StateOp::Delete { ns, key } => Ok(json!(
                store.delete(owner, &ns, &key).await.map_err(internal)?
            )),
            StateOp::Compare { ns, key, candidate } => {
                match store
                    .compare(owner, &ns, &key, &candidate)
                    .await
                    .map_err(internal)?
                {
                    StateCompareOutcome::Match => Ok(json!(true)),
                    StateCompareOutcome::NoMatch | StateCompareOutcome::Missing => Ok(json!(false)),
                    StateCompareOutcome::NotHash => Err(refusal(
                        "not_hash",
                        &format!("state {ns:?}/{key:?} is a value entry; use state_get"),
                    )),
                }
            }
            StateOp::Cas {
                ns,
                key,
                expected,
                value,
                opts,
            } => {
                let write = to_write(value, opts.mode)?;
                let outcome = store
                    .cas(owner, &ns, &key, expected, write, opts.ttl_ms, max_keys)
                    .await
                    .map_err(internal)?;
                match outcome {
                    StateWriteOutcome::Written(_) => Ok(json!(true)),
                    StateWriteOutcome::VersionMismatch => Ok(json!(false)),
                    StateWriteOutcome::KeyLimit => Err(key_limit(max_keys)),
                }
            }
        }
    }
}

fn internal(e: crate::store::StoreError) -> Value {
    // A draft run's layer, decided or taken over since it started.
    if matches!(e, crate::store::StoreError::DraftLayerGone) {
        return refusal(
            crate::model::DRAFT_LAYER_GONE,
            crate::model::DRAFT_LAYER_GONE_MESSAGE,
        );
    }
    // The store already logged the underlying error; the script sees only that it failed.
    tracing::warn!(error = %e, "script state operation failed");
    refusal("internal", "state store operation failed")
}

fn key_limit(max: u64) -> Value {
    refusal(
        "key_limit",
        &format!("state holds the maximum of {max} keys"),
    )
}

fn invalid(message: String) -> Value {
    refusal("invalid_argument", &message)
}

/// Operations that run an argon2id hash or verification.
fn needs_argon2(op: &StateOp) -> bool {
    match op {
        StateOp::Compare { .. } => true,
        StateOp::Set { opts, .. } | StateOp::Cas { opts, .. } => opts.mode == StateMode::Hash,
        StateOp::Get { .. } | StateOp::Delete { .. } => false,
    }
}

fn to_write(value: Value, mode: StateMode) -> Result<StateWrite, Value> {
    match (mode, value) {
        (StateMode::Value, v) => Ok(StateWrite::Value(v)),
        (StateMode::Hash, Value::String(s)) => Ok(StateWrite::Hash(s)),
        (StateMode::Hash, _) => Err(invalid("a hash-mode value must be a string".to_owned())),
    }
}

/// Pure checks, before any budget is charged or the database is touched.
pub fn validate(op: &StateOp, limits: &StateLimits) -> Result<(), Value> {
    let (ns, key) = match op {
        StateOp::Get { ns, key }
        | StateOp::Set { ns, key, .. }
        | StateOp::Delete { ns, key }
        | StateOp::Compare { ns, key, .. }
        | StateOp::Cas { ns, key, .. } => (ns, key),
    };
    for (what, name) in [("namespace", ns), ("key", key)] {
        if name.is_empty() || name.len() > MAX_NAME_BYTES {
            return Err(invalid(format!(
                "{what} must be 1 to {MAX_NAME_BYTES} bytes long"
            )));
        }
    }
    let (size, opts) = match op {
        StateOp::Set { value, opts, .. } | StateOp::Cas { value, opts, .. } => {
            (encoded_len(value), Some(opts))
        }
        StateOp::Compare { candidate, .. } => (candidate.len(), None),
        _ => (0, None),
    };
    if size > limits.max_value_bytes {
        return Err(refusal(
            "value_too_large",
            &format!(
                "value is {size} bytes, the limit is {} (SY_STATE_MAX_VALUE_BYTES)",
                limits.max_value_bytes
            ),
        ));
    }
    if let Some(WriteOpts {
        ttl_ms: Some(ttl), ..
    }) = opts
    {
        ttl_in_range(*ttl).map_err(invalid)?;
    }
    if let StateOp::Set { value, opts, .. } | StateOp::Cas { value, opts, .. } = op
        && opts.mode == StateMode::Hash
        && !value.is_string()
    {
        return Err(invalid("a hash-mode value must be a string".to_owned()));
    }
    if let StateOp::Cas { expected, .. } = op {
        expected_in_range(*expected).map_err(invalid)?;
    }
    Ok(())
}

/// A TTL's range, for a script's write and a person's (issue #81) alike.
pub fn ttl_in_range(ttl_ms: i64) -> Result<(), String> {
    if (1..=MAX_TTL_MS).contains(&ttl_ms) {
        Ok(())
    } else {
        Err(format!(
            "ttl must be positive and at most {} seconds",
            MAX_TTL_MS / 1000
        ))
    }
}

/// An `expected_version`'s range: `0` (absent) or a version.
pub fn expected_in_range(expected: i64) -> Result<(), String> {
    if expected < 0 {
        Err("expected_version must be 0 (only if absent) or a version".to_owned())
    } else {
        Ok(())
    }
}

/// A value is measured as its JSON encoding — what the `jsonb` column receives.
fn encoded_len(value: &Value) -> usize {
    serde_json::to_string(value).map_or(usize::MAX, |e| e.len())
}

#[cfg(test)]
#[path = "state_tests.rs"]
mod tests;
