//! What a hook keeps of a request and what its script sees (roadmap Fáze 3, R3/T4/T5): the body
//! (JSON when sent as JSON, else the UTF-8 text), the delivery id (the preset's header, else
//! `sha256(body)` — so an identical body without an id is a duplicate too), the body fingerprint
//! deduped on besides the id ([`body_fingerprint`]), the event type and the allowlisted headers. Never the signature or the token (`Verify::secret_headers`).

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use http::HeaderMap;
use serde_json::{Value, json};

use crate::model::Verify;
use crate::model::trigger::{HmacSpec, Preset};
use crate::store::sha256_hex;

/// The longest delivery id taken from a header; a longer one is hashed instead.
const MAX_DELIVERY_ID: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BodyError {
    #[error("the body is not UTF-8")]
    NotUtf8,
    #[error("the body is not valid JSON")]
    BadJson,
}

/// The body as stored: parsed when `Content-Type` is JSON, else a string.
pub fn parse_body(content_type: Option<&str>, raw: &[u8]) -> Result<Value, BodyError> {
    let text = std::str::from_utf8(raw).map_err(|_| BodyError::NotUtf8)?;
    let is_json = content_type.is_some_and(|ct| {
        let essence = ct.split(';').next().unwrap_or_default().trim();
        essence.eq_ignore_ascii_case("application/json")
            || essence.to_ascii_lowercase().ends_with("+json")
    });
    if is_json {
        serde_json::from_str(text).map_err(|_| BodyError::BadJson)
    } else {
        Ok(Value::String(text.to_owned()))
    }
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

/// The delivery's id: the preset's header, or the hex sha256 of the raw body.
pub fn delivery_id(spec: &Verify, headers: &HeaderMap, raw: &[u8]) -> String {
    spec.delivery_header
        .as_deref()
        .and_then(|h| header(headers, h))
        .filter(|v| v.len() <= MAX_DELIVERY_ID)
        .map(str::to_owned)
        .unwrap_or_else(|| sha256_hex(raw))
}

/// What a delivery is deduped on besides its id (Rozhodnutí 3/O5): `sha256(body)` when the
/// signature covers no timestamp — the id header is not signed, so a captured delivery re-sent
/// under a new id must still be a duplicate. `None` with a signed timestamp: its window bounds a
/// replay, and the same body may legitimately arrive again later.
pub fn body_fingerprint(spec: &Verify, raw: &[u8]) -> Option<String> {
    match &spec.preset {
        Preset::Hmac(HmacSpec {
            timestamp: Some(_), ..
        }) => None,
        Preset::Hmac(_) | Preset::Token(_) => Some(sha256_hex(raw)),
    }
}

/// `event().type`: the type header, else the JSON pointer into the body, else `None`.
pub fn event_type(spec: &Verify, headers: &HeaderMap, body: &Value) -> Option<String> {
    if let Some(t) = spec.type_header.as_deref().and_then(|h| header(headers, h)) {
        return Some(t.to_owned());
    }
    let pointer = spec.type_pointer.as_deref().filter(|p| !p.is_empty())?;
    match body.pointer(pointer)? {
        Value::String(s) => Some(s.clone()),
        Value::Null => None,
        other => Some(other.to_string()),
    }
}

/// The value a verified URL handshake is answered with (Rozhodnutí 5/O2): the string at the
/// challenge's `pointer` when the body's `type_pointer` holds its `type`. `None`: an ordinary
/// delivery. Only called after the signature verified.
pub fn challenge_answer(spec: &Verify, body: &Value) -> Option<String> {
    let c = spec.challenge.as_ref()?;
    if body.pointer(&c.type_pointer)?.as_str()? != c.type_value {
        return None;
    }
    body.pointer(&c.pointer)?.as_str().map(str::to_owned)
}

/// The headers kept with the delivery: the preset's and the allowlist, lower-cased.
pub fn kept_headers(spec: &Verify, headers: &HeaderMap) -> BTreeMap<String, String> {
    let secret = spec.secret_headers();
    spec.kept_headers()
        .into_iter()
        .filter(|h| !secret.contains(h))
        .filter_map(|h| header(headers, h).map(|v| (h.to_owned(), v.to_owned())))
        .collect()
}

/// `event()` for a hook delivery.
pub fn hook_event(
    delivery_id: &str,
    event_type: Option<&str>,
    received_at: DateTime<Utc>,
    headers: &Value,
    body: &Value,
) -> Value {
    json!({
        "type": event_type,
        "delivery_id": delivery_id,
        "received_at": received_at.to_rfc3339(),
        "headers": headers,
        "body": body,
    })
}

/// `event()` for a schedule firing.
pub fn schedule_event(
    firing_id: &str,
    scheduled_for: DateTime<Utc>,
    fired_at: DateTime<Utc>,
) -> Value {
    json!({
        "type": "schedule",
        "delivery_id": firing_id,
        "received_at": fired_at.to_rfc3339(),
        "scheduled_for": scheduled_for.to_rfc3339(),
        "headers": {},
        "body": null,
    })
}

#[cfg(test)]
mod tests {
    use http::HeaderValue;

    use super::*;

    fn github() -> Verify {
        serde_json::from_value::<Verify>(json!({
            "preset": "hmac", "header": "X-Hub-Signature-256", "algorithm": "sha256",
            "encoding": "hex", "prefix": "sha256=", "delivery_header": "X-GitHub-Delivery",
            "type_header": "X-GitHub-Event", "type_pointer": "/action", "headers": ["user-agent"]
        }))
        .unwrap()
        .normalize()
        .unwrap()
    }

    fn headers() -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in [
            ("x-hub-signature-256", "sha256=abc"),
            ("x-github-delivery", "d-1"),
            ("x-github-event", "push"),
            ("user-agent", "GitHub-Hookshot"),
            ("cookie", "secret"),
        ] {
            h.insert(k, HeaderValue::from_static(v));
        }
        h
    }

    #[test]
    fn only_allowlisted_headers_are_kept_never_the_signature() {
        let kept = kept_headers(&github(), &headers());
        assert_eq!(
            kept.keys().map(String::as_str).collect::<Vec<_>>(),
            vec!["user-agent", "x-github-delivery", "x-github-event"]
        );
    }

    #[test]
    fn the_id_comes_from_the_header_else_the_body_hash() {
        assert_eq!(delivery_id(&github(), &headers(), b"{}"), "d-1");
        let none = delivery_id(&github(), &HeaderMap::new(), b"{}");
        assert_eq!(none, sha256_hex(b"{}"));
        assert_ne!(none, delivery_id(&github(), &HeaderMap::new(), b"{ }"));
    }

    #[test]
    fn the_body_is_fingerprinted_unless_a_timestamp_is_signed() {
        assert_eq!(body_fingerprint(&github(), b"{}"), Some(sha256_hex(b"{}")));
        let token: Verify =
            serde_json::from_value(json!({"preset": "token", "header": "x-token"})).unwrap();
        assert_eq!(body_fingerprint(&token, b"x"), Some(sha256_hex(b"x")));
        let slack: Verify = serde_json::from_value(json!({
            "preset": "hmac", "header": "x-sig", "algorithm": "sha256", "encoding": "hex",
            "timestamp": {"header": "x-ts", "window_secs": 300, "signed": "v0:{timestamp}:{body}"}
        }))
        .unwrap();
        assert_eq!(body_fingerprint(&slack, b"x"), None);
    }

    #[test]
    fn a_challenge_is_answered_only_for_its_type() {
        let mut spec = github();
        let body = json!({"type": "url_verification", "challenge": "abc"});
        assert_eq!(challenge_answer(&spec, &body), None);
        spec.challenge =
            serde_json::from_value(json!({"type": "url_verification", "pointer": "/challenge"}))
                .unwrap();
        assert_eq!(challenge_answer(&spec, &body).as_deref(), Some("abc"));
        let event = json!({"type": "event_callback", "challenge": "abc"});
        assert_eq!(challenge_answer(&spec, &event), None);
        assert_eq!(challenge_answer(&spec, &json!("url_verification")), None);
    }

    #[test]
    fn the_type_comes_from_the_header_else_the_pointer() {
        let body = json!({"action": "opened"});
        assert_eq!(
            event_type(&github(), &headers(), &body).as_deref(),
            Some("push")
        );
        assert_eq!(
            event_type(&github(), &HeaderMap::new(), &body).as_deref(),
            Some("opened")
        );
        assert_eq!(event_type(&github(), &HeaderMap::new(), &json!({})), None);
    }

    #[test]
    fn a_json_body_parses_and_any_other_text_stays_text() {
        assert_eq!(
            parse_body(Some("application/json; charset=utf-8"), br#"{"a":1}"#),
            Ok(json!({"a": 1}))
        );
        assert_eq!(
            parse_body(Some("application/x-www-form-urlencoded"), b"a=1"),
            Ok(json!("a=1"))
        );
        assert_eq!(
            parse_body(Some("application/json"), b"{"),
            Err(BodyError::BadJson)
        );
        assert_eq!(parse_body(None, &[0xff, 0xfe]), Err(BodyError::NotUtf8));
    }
}
