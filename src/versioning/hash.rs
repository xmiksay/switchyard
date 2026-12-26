//! Version and change-set hashes (R2c/T3). A version's hash covers its kind, slug, tombstone flag,
//! content and the hashes of the dependency versions it pins, so a dependency change changes
//! every dependent's hash (approvals.md: "Hash pokrývá … hashe odkazovaných instancí").
//! The approver's UI shows the set hash; approval compares it with the server's.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use uuid::Uuid;

use crate::model::ObjectKind;
use crate::store::sha256_hex;

/// `deps`: `"<kind>:<slug>"` -> that dependency's version hash.
pub fn version_hash(
    kind: ObjectKind,
    slug: &str,
    deleted: bool,
    content: &Value,
    deps: &BTreeMap<String, String>,
) -> String {
    let doc = json!({
        "kind": kind.as_str(),
        "slug": slug,
        "deleted": deleted,
        "content": content,
        "deps": deps,
    });
    // `serde_json` without `preserve_order` writes object keys sorted, so this is canonical.
    sha256_hex(doc.to_string().as_bytes())
}

/// The hash of a change set: its `(version id, version hash)` pairs in id order.
pub fn set_hash(entries: &[(Uuid, String)]) -> String {
    let mut sorted: Vec<_> = entries.iter().collect();
    sorted.sort();
    let text: String = sorted.iter().map(|(id, h)| format!("{id}:{h}\n")).collect();
    sha256_hex(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(content: Value, deps: &[(&str, &str)]) -> String {
        let deps = deps
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        version_hash(ObjectKind::Script, "s", false, &content, &deps)
    }

    #[test]
    fn hash_is_stable_and_ignores_key_order() {
        let a: Value = serde_json::from_str(r#"{"a":1,"b":[1,2]}"#).unwrap();
        let b: Value = serde_json::from_str(r#"{"b":[1,2],"a":1}"#).unwrap();
        assert_eq!(h(a, &[]), h(b, &[]));
    }

    #[test]
    fn a_dependency_hash_changes_the_dependent_hash() {
        let c = json!({"source": "1"});
        assert_ne!(
            h(c.clone(), &[("instance:x", "aaa")]),
            h(c, &[("instance:x", "bbb")])
        );
    }

    #[test]
    fn a_tombstone_hashes_differently() {
        let c = json!({"source": "1"});
        let deps = BTreeMap::new();
        assert_ne!(
            version_hash(ObjectKind::Script, "s", false, &c, &deps),
            version_hash(ObjectKind::Script, "s", true, &c, &deps)
        );
    }

    #[test]
    fn set_hash_ignores_entry_order() {
        let a = (Uuid::from_u128(1), "x".to_owned());
        let b = (Uuid::from_u128(2), "y".to_owned());
        assert_eq!(set_hash(&[a.clone(), b.clone()]), set_hash(&[b, a.clone()]));
        assert_ne!(
            set_hash(std::slice::from_ref(&a)),
            set_hash(&[(a.0, "z".into())])
        );
    }
}
