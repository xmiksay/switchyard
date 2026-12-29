//! A JSON result (`$SY_RESULT`) masked as JSON when that is safe, as text otherwise (#59).
//!
//! Masking a parsed value sees only what serde decoded: a number holding a secret is rewritten
//! by the round trip (`1.50` → `1.5`, twenty digits → an `f64` keeping seventeen of them) and no
//! longer matches it, and an escape can hide one (`"\n1234567"` decodes to a newline). So JSON
//! masking is used only when every occurrence of every secret in the raw bytes lies wholly
//! inside a string or key, and when what it writes back holds no secret at all; anything else is
//! masked as text, as before — that may break the JSON, never reveal a secret.

use serde_json::Value;

use super::output::{Captured, MASK, Output, finish, forms, mask_text, occurrences};

/// Masks every secret in every string (keys too) of a JSON value; a number or boolean whose
/// whole text *is* a secret becomes the string `***`. One that merely contains a secret's digits
/// stays a number: [`finish_json`] masks a result like that as text instead.
pub fn mask_json(value: Value, secrets: &[impl AsRef<[u8]>]) -> Value {
    match value {
        Value::String(s) => Value::String(mask_text(&s, secrets)),
        Value::Array(items) => {
            Value::Array(items.into_iter().map(|v| mask_json(v, secrets)).collect())
        }
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| (mask_text(&k, secrets), mask_json(v, secrets)))
                .collect(),
        ),
        Value::Null => Value::Null,
        other => {
            let text = other.to_string();
            if secrets.iter().any(|s| s.as_ref() == text.as_bytes()) {
                Value::String(MASK.to_owned())
            } else {
                other
            }
        }
    }
}

/// A JSON result ready to record: when it was read whole, parses and holds secrets only inside
/// strings and keys, masked as JSON ([`mask_json`]) and written back; otherwise masked and cut
/// as text ([`finish`]) — the error that quotes it then says it is no valid JSON.
pub fn finish_json(captured: &Captured, max: usize, secrets: &[impl AsRef<[u8]>]) -> Output {
    if captured.total <= max as u64
        && only_in_strings(&captured.kept, secrets)
        && let Ok(v) = serde_json::from_slice::<Value>(&captured.kept)
    {
        let text = mask_json(v, secrets).to_string();
        if mask_text(&text, secrets) == text {
            return Output {
                text,
                bytes: captured.total,
                truncated: false,
            };
        }
    }
    finish(captured, max, secrets)
}

/// Whether every occurrence of every secret (in each of its [`forms`]) in `data` lies wholly
/// between the quotes of one string.
fn only_in_strings(data: &[u8], secrets: &[impl AsRef<[u8]>]) -> bool {
    let strings = string_spans(data);
    secrets.iter().flat_map(|s| forms(s.as_ref())).all(|s| {
        occurrences(data, &s).all(|at| {
            let k = strings.partition_point(|&(start, _)| start <= at);
            k > 0 && at + s.len() <= strings[k - 1].1
        })
    })
}

/// The byte spans of every string's content (between its quotes) in JSON text, in order. Text
/// that is no valid JSON gets spans too; it fails to parse after.
fn string_spans(data: &[u8]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        if data[i] == b'"' {
            let start = i + 1;
            i = start;
            while i < data.len() && data[i] != b'"' {
                i += if data[i] == b'\\' { 2 } else { 1 };
            }
            out.push((start, i.min(data.len())));
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn result(data: &str, secrets: &[&str]) -> Output {
        let mut c = Captured::default();
        c.push(data.as_bytes(), usize::MAX);
        finish_json(&c, 1000, secrets)
    }

    #[test]
    fn a_secret_only_in_strings_and_keys_is_masked_as_json() {
        let out = result(
            r#" {"msg": "pw hunter2-long", "hunter2-long": 3, "n": 1423} "#,
            &["hunter2-long"],
        );
        assert_eq!(out.text, r#"{"***":3,"msg":"pw ***","n":1423}"#);
        let v: Value = serde_json::from_str(&out.text).unwrap();
        assert_eq!(v["n"], json!(1423));
        // A quote in the secret: found escaped, still valid JSON.
        let out = result(r#"{"s": "ab\"cdefgh"}"#, &["ab\"cdefgh"]);
        assert_eq!(out.text, r#"{"s":"***"}"#);
    }

    #[test]
    fn a_secret_touching_a_number_or_literal_is_masked_as_text() {
        // Twenty-three digits: serde would keep seventeen of them as an f64.
        let long = "12345678901234567890123";
        let out = result(&format!(r#"{{"n": {long}}}"#), &[long]);
        assert_eq!(out.text, r#"{"n": ***}"#);
        // `1.50` round-trips to `1.5`, which matches no secret.
        assert_eq!(result(r#"{"x": 1.50}"#, &["1.50"]).text, r#"{"x": ***}"#);
        // A number holding a long secret's digits.
        let out = result(r#"{"x": 912345678, "s": "ok"}"#, &["12345678"]);
        assert_eq!(out.text, r#"{"x": 9***, "s": "ok"}"#);
        let out = result(r#"{"count": 1423, "id": 42, "s": "x42"}"#, &["42"]);
        assert_eq!(out.text, r#"{"count": 1***3, "id": ***, "s": "x***"}"#);
        assert_eq!(result("[true]", &["true"]).text, "[***]");
        // Across a string's edge.
        assert_eq!(result(r#"["ab","cd"]"#, &[r#"b",""#]).text, r#"["a***cd"]"#);
    }

    #[test]
    fn an_escape_that_hides_a_secret_is_masked_as_text() {
        // `\n1234567` decodes to a newline and digits, and is written back as the secret.
        let out = result(r#"{"s": "\n1234567"}"#, &[r"n1234567"]);
        assert_eq!(out.text, r#"{"s": "\***"}"#);
    }

    #[test]
    fn what_is_no_json_or_too_big_is_masked_and_cut_as_text() {
        assert_eq!(result("not json 42", &["42"]).text, "not json ***");
        let big = format!(r#"{{"a":"{}"}}"#, "x".repeat(50));
        let mut c = Captured::default();
        c.push(big.as_bytes(), 100);
        let out = finish_json(&c, 10, &["42"]);
        assert!(out.truncated);
        assert_eq!(out.text.len(), 10);
        assert_eq!(result(r#"{"a": 1}"#, &[] as &[&str]).text, r#"{"a":1}"#);
    }

    #[test]
    fn json_masks_strings_keys_and_a_number_that_is_a_secret() {
        let v = json!({"k1234": "a1234b", "n": 1234, "c": 12345, "m": 7, "z": null});
        assert_eq!(
            mask_json(v, &["1234"]),
            json!({"k***": "a***b", "n": MASK, "c": 12345, "m": 7, "z": null})
        );
        let v = json!({"b": true, "f": false, "x": 1.5, "y": 21.53});
        assert_eq!(
            mask_json(v, &["true", "1.5"]),
            json!({"b": MASK, "f": false, "x": MASK, "y": 21.53})
        );
    }
}
