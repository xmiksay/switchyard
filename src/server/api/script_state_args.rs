//! The request shapes of `/api/state` and the MCP `state.*` tools (issue #81). Every one refuses
//! an unknown field, so a misspelled `partition` is an error, never the default space.

use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// An entry's address.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EntryAddr {
    #[serde(default)]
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

/// `PUT /api/state/entry`'s body.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StateSet {
    #[serde(default, deserialize_with = "present")]
    pub value: Option<Value>,
    #[serde(default)]
    pub hash: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub ttl_ms: Option<Option<i64>>,
    #[serde(default)]
    pub expected_version: Option<i64>,
}

/// `PATCH /api/state/entry`'s body. `ttl_ms` is required: absent is refused, not read as
/// "no expiry".
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StateRetime {
    #[serde(default, deserialize_with = "present")]
    pub ttl_ms: Option<Option<i64>>,
    #[serde(default)]
    pub expected_version: Option<i64>,
}

/// `DELETE /api/state/entry`'s query: the address plus its optional guard (one strict struct —
/// `flatten` would not combine with `deny_unknown_fields`).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StateDelete {
    #[serde(default)]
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

/// No query parameter at all (`GET /api/state/partitions`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NoParams {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_refuses_a_misspelled_partition() {
        let typo = serde_json::json!({"partiton": "personal", "namespace": "n", "key": "k"});
        assert!(serde_json::from_value::<EntryAddr>(typo.clone()).is_err());
        assert!(serde_json::from_value::<StateDelete>(typo).is_err());
        let ok = serde_json::json!({"namespace": "n", "key": "k", "expected_version": 2});
        let d = serde_json::from_value::<StateDelete>(ok).map(|d| d.expected_version);
        assert_eq!(d.ok(), Some(Some(2)));
    }

    #[test]
    fn a_retime_tells_an_absent_ttl_from_a_null_one() {
        let parse = |v: Value| serde_json::from_value::<StateRetime>(v).map(|r| r.ttl_ms);
        assert_eq!(parse(serde_json::json!({})).ok(), Some(None));
        assert_eq!(
            parse(serde_json::json!({"ttl_ms": null})).ok(),
            Some(Some(None))
        );
        assert_eq!(
            parse(serde_json::json!({"ttl_ms": 5})).ok(),
            Some(Some(Some(5)))
        );
    }
}
