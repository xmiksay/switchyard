//! The run's side of `state_get` / `state_set` / `state_delete` / `state_compare` / `state_cas`
//! (design §5, *Stav*). The VM thread sends a fully marshalled [`StateOp`]; this module validates
//! it against the operator's [`StateLimits`], charges the run's budgets and calls
//! [`StateStore`].
//!
//! - **Partitioning:** every operation is scoped to [`StateAccess::owner_id`] — the owner of the
//!   endpoint plan the script runs on. A script has no way to name another owner.
//! - **Budgets (I6):** every operation reserves one call from the run's call budget, exactly as
//!   one upstream request does; `state_compare` additionally counts against
//!   `SY_STATE_MAX_COMPARES` per run, because each one is an argon2id verification. A wall-clock
//!   deadline already in the past terminates the script instead of answering.
//! - **Errors** are the same tagged `{kind, message}` object `api()` uses, so a script handles
//!   both with one idiom.

use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::model::{StateCompareOutcome, StateLimits, StateMode, StateWrite, StateWriteOutcome};
use crate::runtime::budget::BudgetMeter;
use crate::runtime::error_object::refusal;
use crate::store::StateStore;

use super::bridge::BridgeReply;

/// Longest namespace or key, in bytes.
pub const MAX_NAME_BYTES: usize = 256;

/// What a run needs to reach its owner's state. `None` on a [`super::ScriptHost`] means the run
/// has no database behind it (unit tests); every `state_*` call then fails with
/// `state_unavailable`.
#[derive(Clone)]
pub struct StateAccess {
    pub store: StateStore,
    pub owner_id: Uuid,
    pub limits: StateLimits,
}

/// Write options shared by `state_set` and `state_cas`.
#[derive(Debug, Clone, PartialEq)]
pub struct WriteOpts {
    pub ttl_ms: Option<i64>,
    pub mode: StateMode,
}

#[derive(Debug, Clone, PartialEq)]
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

pub struct StateCall {
    pub op: StateOp,
    pub reply: oneshot::Sender<BridgeReply>,
}

/// Per-run state servicing: the access handle, the run's budget meter and its compare counter.
pub struct StateHost<'a> {
    access: Option<&'a StateAccess>,
    meter: &'a BudgetMeter,
    compares: AtomicU32,
}

impl<'a> StateHost<'a> {
    pub fn new(access: Option<&'a StateAccess>, meter: &'a BudgetMeter) -> Self {
        Self {
            access,
            meter,
            compares: AtomicU32::new(0),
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

        let store = &access.store;
        let owner = access.owner_id;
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
                let max = access.limits.max_compares;
                if self.compares.fetch_add(1, Ordering::Relaxed) >= max {
                    return Err(refusal(
                        "compare_limit",
                        &format!("state_compare is limited to {max} calls per run"),
                    ));
                }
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
        && *ttl <= 0
    {
        return Err(invalid("ttl must be positive".to_owned()));
    }
    if let StateOp::Cas { expected, .. } = op
        && *expected < 0
    {
        return Err(invalid(
            "expected_version must be 0 or a version".to_owned(),
        ));
    }
    Ok(())
}

/// A value is measured as its JSON encoding — what the `jsonb` column receives.
fn encoded_len(value: &Value) -> usize {
    serde_json::to_string(value).map_or(usize::MAX, |e| e.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> WriteOpts {
        WriteOpts {
            ttl_ms: None,
            mode: StateMode::Value,
        }
    }

    fn set(ns: &str, key: &str, value: Value) -> StateOp {
        StateOp::Set {
            ns: ns.into(),
            key: key.into(),
            value,
            opts: opts(),
        }
    }

    fn kind(err: Value) -> String {
        err["kind"].as_str().unwrap_or_default().to_owned()
    }

    #[test]
    fn names_must_be_non_empty_and_bounded() {
        let limits = StateLimits::default();
        assert!(validate(&set("ns", "k", json!(1)), &limits).is_ok());
        assert_eq!(
            kind(validate(&set("", "k", json!(1)), &limits).unwrap_err()),
            "invalid_argument"
        );
        let long = "k".repeat(MAX_NAME_BYTES + 1);
        assert_eq!(
            kind(validate(&set("ns", &long, json!(1)), &limits).unwrap_err()),
            "invalid_argument"
        );
    }

    #[test]
    fn values_over_the_limit_are_refused() {
        let limits = StateLimits {
            max_value_bytes: 10,
            ..StateLimits::default()
        };
        assert!(validate(&set("ns", "k", json!("short")), &limits).is_ok());
        let err = validate(&set("ns", "k", json!("x".repeat(9))), &limits).unwrap_err();
        assert_eq!(kind(err), "value_too_large");
    }

    #[test]
    fn ttl_and_expected_version_must_be_sane() {
        let limits = StateLimits::default();
        let op = StateOp::Set {
            ns: "ns".into(),
            key: "k".into(),
            value: json!(1),
            opts: WriteOpts {
                ttl_ms: Some(0),
                mode: StateMode::Value,
            },
        };
        assert_eq!(
            kind(validate(&op, &limits).unwrap_err()),
            "invalid_argument"
        );
        let op = StateOp::Cas {
            ns: "ns".into(),
            key: "k".into(),
            expected: -1,
            value: json!(1),
            opts: opts(),
        };
        assert_eq!(
            kind(validate(&op, &limits).unwrap_err()),
            "invalid_argument"
        );
    }

    #[test]
    fn hash_mode_needs_a_string() {
        assert!(to_write(json!("pin"), StateMode::Hash).is_ok());
        assert_eq!(
            kind(to_write(json!(1234), StateMode::Hash).unwrap_err()),
            "invalid_argument"
        );
    }

    #[tokio::test]
    async fn without_a_store_every_operation_is_unavailable() {
        let meter = BudgetMeter::new(crate::model::Budgets::default());
        let host = StateHost::new(None, &meter);
        match host
            .service(StateOp::Get {
                ns: "a".into(),
                key: "b".into(),
            })
            .await
        {
            BridgeReply::Refused(e) => assert_eq!(kind(e), "state_unavailable"),
            _ => panic!("expected a refusal"),
        }
    }
}
