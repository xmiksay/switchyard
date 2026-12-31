//! The request shapes of `/api/state` and the MCP `state.*` tools (issue #81) — one set for
//! both: a tool's arguments are an [`EntryAddr`] plus the HTTP body's fields. Every one refuses
//! an unknown field, so a misspelled `partition` is an error, never the default space; a named
//! `partition` that is empty or `null` is refused too (issue #86).

use std::fmt;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// The refusal of an empty or `null` partition: naming one means naming it.
pub(crate) const BLANK_PARTITION: &str = "partition: an empty one is refused; name space, personal or draft:<version id> (or omit it \
     for the space)";

/// A named `partition` is a non-empty string: absent is the space, `null` or `""` an error.
fn named_partition<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    match Option::<String>::deserialize(d)? {
        Some(s) if !s.is_empty() => Ok(Some(s)),
        _ => Err(D::Error::custom(BLANK_PARTITION)),
    }
}

/// An entry's address.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EntryAddr {
    #[serde(default, deserialize_with = "named_partition")]
    pub partition: Option<String>,
    pub namespace: String,
    pub key: String,
}

/// A present JSON `null` is `Some(Null)` / `Some(None)`, not "absent".
pub(crate) fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// The plaintext of a `hash` write. Its `Debug` never prints it, and a wrong JSON type is
/// refused with a fixed message — serde's own would echo the input.
#[derive(Clone)]
pub(crate) struct Plaintext(pub String);

impl fmt::Debug for Plaintext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Plaintext(***)")
    }
}

impl<'de> Deserialize<'de> for Plaintext {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)
            .map(Self)
            .map_err(|_| D::Error::custom("hash: expected a string (the plaintext to hash)"))
    }
}

/// `PUT /api/state/entry`'s body (MCP `state.set`: plus the address).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StateSet {
    #[serde(default, deserialize_with = "present")]
    pub value: Option<Value>,
    #[serde(default)]
    pub hash: Option<Plaintext>,
    #[serde(default, deserialize_with = "present")]
    pub ttl_ms: Option<Option<i64>>,
    #[serde(default)]
    pub expected_version: Option<i64>,
}

/// `PATCH /api/state/entry`'s body (MCP `state.ttl`: plus the address). `ttl_ms` is required:
/// absent is refused, not read as "no expiry".
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StateRetime {
    #[serde(default, deserialize_with = "present")]
    pub ttl_ms: Option<Option<i64>>,
    #[serde(default)]
    pub expected_version: Option<i64>,
}

/// `DELETE /api/state/entry`'s query and MCP `state.delete`'s arguments: the address plus its
/// optional guard (one strict struct — `flatten` would not combine with `deny_unknown_fields`).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StateDelete {
    #[serde(default, deserialize_with = "named_partition")]
    pub partition: Option<String>,
    pub namespace: String,
    pub key: String,
    #[serde(default)]
    pub expected_version: Option<i64>,
}

impl StateDelete {
    pub(crate) fn addr(&self) -> EntryAddr {
        EntryAddr {
            partition: self.partition.clone(),
            namespace: self.namespace.clone(),
            key: self.key.clone(),
        }
    }
}

/// What an `expected_version` guards: a set may also create (`0`: only if absent); a re-time or
/// a delete acts on an entry that exists, so it names that entry's version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Guarded {
    Set,
    Existing,
}

/// The one check of an `expected_version` (`PUT`, `PATCH`, `DELETE` and their MCP tools).
pub(crate) fn check_expected(expected: Option<i64>, op: Guarded) -> Result<(), String> {
    match (expected, op) {
        (None, _) => Ok(()),
        (Some(v), Guarded::Set) if v >= 0 => Ok(()),
        (Some(_), Guarded::Set) => {
            Err("expected_version must be 0 (only if absent) or a version".into())
        }
        (Some(v), Guarded::Existing) if v >= 1 => Ok(()),
        (Some(_), Guarded::Existing) => Err(
            "expected_version must be the entry's version (≥ 1); 0 (only if absent) is for a set"
                .into(),
        ),
    }
}

/// A raw list query naming its `partition` blank (`?partition=`). The list contract drops an
/// empty value, which would read the space instead.
pub(crate) fn blank_in_query(raw: Option<&str>) -> bool {
    url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes())
        .any(|(k, v)| k == "partition" && v.is_empty())
}

/// MCP `state.list`'s arguments naming their `partition` blank: `""` or `null`, alone or in an
/// array (the list contract skips both).
pub(crate) fn blank_in_args(args: &Value) -> bool {
    let blank = |v: &Value| v.is_null() || v.as_str() == Some("");
    match args.get("partition") {
        None => false,
        Some(Value::Array(a)) => a.is_empty() || a.iter().any(blank),
        Some(v) => blank(v),
    }
}

/// No query parameter at all (`GET /api/state/partitions`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NoParams {}

#[cfg(test)]
#[path = "script_state_args_tests.rs"]
mod tests;
