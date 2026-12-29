//! `deserialize_with` for the `name → text` maps of a definition (`env`, a skill's `files`): a
//! value that is not a string is refused with a message naming the key and how to fix it, never
//! coerced. YAML reads an unquoted `VERSION: 2` as a number, and the SPA turns YAML into JSON
//! before the API sees it, so without this the author got serde's bare "invalid type: integer".

use std::collections::BTreeMap;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

pub fn env<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    strings(d, "env")
}

pub fn files<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    strings(d, "files")
}

fn strings<'de, D: Deserializer<'de>>(
    d: D,
    field: &str,
) -> Result<BTreeMap<String, String>, D::Error> {
    BTreeMap::<String, Value>::deserialize(d)?
        .into_iter()
        .map(|(k, v)| match v {
            Value::String(s) => Ok((k, s)),
            other => Err(D::Error::custom(not_a_string(field, &k, &other))),
        })
        .collect()
}

/// `env.VERSION must be a string — quote it: "2"`.
fn not_a_string(field: &str, key: &str, value: &Value) -> String {
    match value {
        Value::Number(_) | Value::Bool(_) => {
            let quoted = Value::String(value.to_string());
            format!("{field}.{key} must be a string — quote it: {quoted}")
        }
        Value::Null => format!("{field}.{key} must be a string — quote it: \"\" (it is empty)"),
        _ => format!("{field}.{key} must be a string"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Deserialize)]
    struct Holder {
        #[serde(default, deserialize_with = "env")]
        env: BTreeMap<String, String>,
    }

    #[test]
    fn a_number_is_refused_with_the_key_and_a_quoted_hint() {
        let err = serde_json::from_str::<Holder>(r#"{"env":{"A":"x","VERSION":2}}"#)
            .expect_err("a number is no string");
        assert!(
            err.to_string()
                .contains(r#"env.VERSION must be a string — quote it: "2""#),
            "{err}"
        );
        let err = serde_norway::from_str::<Holder>("env:\n  DEBUG: true\n").expect_err("bool");
        assert!(
            err.to_string()
                .contains(r#"env.DEBUG must be a string — quote it: "true""#),
            "{err}"
        );
    }

    #[test]
    fn strings_pass_unchanged() {
        let h: Holder = serde_norway::from_str("env:\n  VERSION: \"2\"\n").expect("quoted");
        assert_eq!(h.env["VERSION"], "2");
    }

    #[test]
    fn null_and_nested_values_are_named_too() {
        let e = not_a_string("files", "a.md", &Value::Null);
        assert!(e.starts_with("files.a.md must be a string"), "{e}");
        let e = not_a_string("env", "X", &serde_json::json!([1]));
        assert_eq!(e, "env.X must be a string");
    }
}
