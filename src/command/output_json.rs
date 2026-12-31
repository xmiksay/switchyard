//! A JSON result (`$SY_RESULT`) masked as JSON when that is safe, as text otherwise (#59).
//!
//! Masking a parsed value sees only what serde decoded: an escape can hide a secret
//! (`"\nabcdefgh"` decodes to a newline) and a number's text is rewritten by the round trip. So JSON
//! masking is used only when every occurrence of every secret in the raw bytes lies wholly
//! inside a string or key, and when what it writes back holds no secret at all; anything else is
//! masked as text, as before — that may break the JSON, never reveal a secret.

use serde_json::Value;

use super::output::{Captured, Output, finish, forms, mask_text, occurrences};

/// Masks every secret in every string (keys too) of a JSON value. A number or literal is left
/// as it is: no number is masked (`output::is_maskable`), and one that merely contains a secret's
/// text makes [`masked_json`] refuse the value instead.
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
        other => other,
    }
}

/// A JSON result ready to record: when it was read whole, parses and holds secrets only inside
/// strings and keys, masked as JSON ([`mask_json`]) and written back; otherwise masked and cut
/// as text ([`finish`]) — the error that quotes it then says it is no valid JSON.
pub fn finish_json(captured: &Captured, max: usize, secrets: &[impl AsRef<[u8]>]) -> Output {
    if captured.total <= max as u64
        && let Some(v) = masked_json(&captured.kept, secrets)
    {
        return Output {
            text: v.to_string(),
            bytes: captured.total,
            truncated: false,
        };
    }
    finish(captured, max, secrets)
}

/// JSON text as a value masked as JSON ([`mask_json`]) — or `None` when that is not safe: the
/// text is no JSON, a secret touches anything but a string's content (a number, a literal, a
/// string's edge), or what masking writes back still holds one. [`finish_json`]'s rule, and an
/// agent's `structured_output` as the runner read it from the CLI's raw line (#59).
pub fn masked_json(data: &[u8], secrets: &[impl AsRef<[u8]>]) -> Option<Value> {
    if !only_in_strings(data, secrets) {
        return None;
    }
    let v = mask_json(serde_json::from_slice::<Value>(data).ok()?, secrets);
    let text = v.to_string();
    (mask_text(&text, secrets) == text).then_some(v)
}

/// [`masked_json`] for a value parsed already: the server's re-check of an agent's
/// `structured_output` as a runner sent it. It sees only the value's own text — a secret in the
/// digits a parse rewrote (`1.0123456700` → `1.01234567`) is gone from it, which is why the
/// runner masks from the CLI's raw text ([`masked_json`]) and leaves such a value out.
pub fn masked_value(v: &Value, secrets: &[impl AsRef<[u8]>]) -> Option<Value> {
    masked_json(v.to_string().as_bytes(), secrets)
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
    fn a_secret_outside_a_string_is_masked_as_text() {
        // Not a number itself, but inside one's text.
        let out = result(r#"{"x": 901234567, "s": "ok"}"#, &["01234567"]);
        assert_eq!(out.text, r#"{"x": 9***, "s": "ok"}"#);
        // Across a string's edge.
        let out = result(r#"["abcdefgh","cd"]"#, &[r#"fgh","cd"#]);
        assert_eq!(out.text, r#"["abcde***"]"#);
        assert_eq!(masked_json(br#"["abcdefgh","cd"]"#, &[r#"fgh","cd"#]), None);
        // In a number's digits the parse would rewrite (#72 review: masked from the raw text).
        assert_eq!(masked_json(br#"{"x":1.0123456700}"#, &["0123456700"]), None);
    }

    #[test]
    fn a_number_or_a_short_value_is_never_masked() {
        // #72: `PORT=443` or a numeric id leaves every number (and the JSON) as it is.
        let out = result(
            r#"{"port": 443, "id": 12345678, "s": "x443"}"#,
            &["443", "12345678"],
        );
        assert_eq!(out.text, r#"{"id":12345678,"port":443,"s":"x443"}"#);
        let v = json!({"x": 1.5, "s": "pw42 hunter2-long"});
        assert_eq!(
            masked_value(&v, &["1.50", "pw42", "hunter2-long"]),
            Some(json!({"x": 1.5, "s": "pw42 ***"}))
        );
    }

    #[test]
    fn an_escape_that_hides_a_secret_is_masked_as_text() {
        // `\nabcdefg` decodes to a newline and letters, and is written back as the secret.
        let out = result(r#"{"s": "\nabcdefg"}"#, &[r"nabcdefg"]);
        assert_eq!(out.text, r#"{"s": "\***"}"#);
    }

    #[test]
    fn what_is_no_json_or_too_big_is_masked_and_cut_as_text() {
        assert_eq!(
            result("not json hunter-22", &["hunter-22"]).text,
            "not json ***"
        );
        let big = format!(r#"{{"a":"{}"}}"#, "x".repeat(50));
        let mut c = Captured::default();
        c.push(big.as_bytes(), 100);
        let out = finish_json(&c, 10, &["hunter-22"]);
        assert!(out.truncated);
        assert_eq!(out.text.len(), 10);
        assert_eq!(result(r#"{"a": 1}"#, &[] as &[&str]).text, r#"{"a":1}"#);
    }

    #[test]
    fn json_masks_strings_and_keys_never_a_scalar() {
        let v = json!({"kabcdefgh": "aabcdefghb", "b": true, "x": 1.5, "z": null});
        assert_eq!(
            mask_json(v, &["abcdefgh", "true", "1.5"]),
            json!({"k***": "a***b", "b": true, "x": 1.5, "z": null})
        );
    }
}
