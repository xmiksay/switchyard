//! Triggers (roadmap Fáze 3): a [`HookDef`] (an inbound webhook) and a [`ScheduleDef`] (cron).
//! Both target an approved **script** directly (Rozhodnutí 3/O1) and carry their stored
//! `problems` — why the trigger may not fire right now (O2).
//!
//! [`Verify`] is the generic verification document stored in `hooks.verify` (T3): a core preset
//! (`hmac` with an optional signed timestamp, or `token`) plus where the delivery id, the event
//! type and the allowlisted headers come from. A plugin's service preset (F5) is only a template
//! of this same document.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::{Scope, Slug};

/// The longest timestamp window an `hmac` preset may accept (and the floor of the delivery
/// retention, so a replay inside the window is always a duplicate).
pub const MAX_TIMESTAMP_WINDOW_SECS: u32 = 3600;
/// How many extra headers a hook may keep.
pub const MAX_ALLOWLISTED_HEADERS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKind {
    Hook,
    Schedule,
}

impl TriggerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            TriggerKind::Hook => "hook",
            TriggerKind::Schedule => "schedule",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HmacAlgorithm {
    Sha256,
    Sha512,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignatureEncoding {
    Hex,
    Base64,
}

/// A signed timestamp (Slack, Stripe): the signature covers `signed` with `{timestamp}` and
/// `{body}` substituted, and the timestamp (unix seconds) must be within `window_secs` of now,
/// either way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimestampSpec {
    pub header: String,
    pub window_secs: u32,
    /// The signed string, e.g. `v0:{timestamp}:{body}`.
    pub signed: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HmacSpec {
    /// The header carrying the signature.
    pub header: String,
    pub algorithm: HmacAlgorithm,
    pub encoding: SignatureEncoding,
    /// Stripped from the header value before decoding (`sha256=`, `v0=`).
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub timestamp: Option<TimestampSpec>,
}

/// A shared token in a header (GitLab's `X-Gitlab-Token`), compared in constant time. Never in
/// the query string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenSpec {
    pub header: String,
    /// Stripped before comparing (`Bearer `).
    #[serde(default)]
    pub prefix: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "preset", rename_all = "snake_case")]
pub enum Preset {
    Hmac(HmacSpec),
    Token(TokenSpec),
}

/// `hooks.verify`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verify {
    #[serde(flatten)]
    pub preset: Preset,
    /// The header naming the delivery (`X-GitHub-Delivery`); without one, `sha256(body)`.
    #[serde(default)]
    pub delivery_header: Option<String>,
    /// The header naming the event type (`X-GitHub-Event`) — `event().type`.
    #[serde(default)]
    pub type_header: Option<String>,
    /// Else a JSON pointer into the body (`/type`).
    #[serde(default)]
    pub type_pointer: Option<String>,
    /// Further headers kept with the delivery and shown to the script (lower-cased).
    #[serde(default)]
    pub headers: Vec<String>,
}

impl Verify {
    /// The headers that authenticate a delivery: never stored, never shown to a script.
    pub fn secret_headers(&self) -> Vec<&str> {
        match &self.preset {
            Preset::Hmac(h) => vec![h.header.as_str()],
            Preset::Token(t) => vec![t.header.as_str()],
        }
    }

    /// Every header kept with a delivery: the preset's own (delivery id, type, timestamp) and the
    /// custom allowlist.
    pub fn kept_headers(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self.headers.iter().map(String::as_str).collect();
        out.extend(self.delivery_header.as_deref());
        out.extend(self.type_header.as_deref());
        if let Preset::Hmac(HmacSpec {
            timestamp: Some(ts),
            ..
        }) = &self.preset
        {
            out.push(ts.header.as_str());
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Lower-cases every header name and checks the document. Every problem, as messages.
    pub fn normalize(mut self) -> Result<Self, Vec<String>> {
        let lower = |h: &mut String| *h = h.trim().to_ascii_lowercase();
        match &mut self.preset {
            Preset::Hmac(h) => {
                lower(&mut h.header);
                if let Some(ts) = &mut h.timestamp {
                    lower(&mut ts.header);
                }
            }
            Preset::Token(t) => lower(&mut t.header),
        }
        for h in self
            .headers
            .iter_mut()
            .chain(self.delivery_header.iter_mut())
            .chain(self.type_header.iter_mut())
        {
            lower(h);
        }
        self.headers.sort();
        self.headers.dedup();
        let errors = self.problems();
        if errors.is_empty() {
            Ok(self)
        } else {
            Err(errors)
        }
    }

    fn problems(&self) -> Vec<String> {
        let mut errors = Vec::new();
        let mut names: Vec<&str> = self.kept_headers();
        names.extend(self.secret_headers());
        for name in names {
            if !valid_header_name(name) {
                errors.push(format!("{name:?} is not a valid header name"));
            }
        }
        for secret in self.secret_headers() {
            if self.kept_headers().contains(&secret) {
                errors.push(format!(
                    "header {secret:?} authenticates the delivery and may not be kept"
                ));
            }
        }
        if self.headers.len() > MAX_ALLOWLISTED_HEADERS {
            errors.push(format!(
                "at most {MAX_ALLOWLISTED_HEADERS} headers may be kept"
            ));
        }
        if let Some(p) = &self.type_pointer
            && !p.is_empty()
            && !p.starts_with('/')
        {
            errors.push("type_pointer must be a JSON pointer starting with '/'".to_owned());
        }
        if let Preset::Hmac(HmacSpec {
            timestamp: Some(ts),
            ..
        }) = &self.preset
        {
            if ts.window_secs == 0 || ts.window_secs > MAX_TIMESTAMP_WINDOW_SECS {
                errors.push(format!(
                    "timestamp.window_secs must be between 1 and {MAX_TIMESTAMP_WINDOW_SECS}"
                ));
            }
            if let Err(e) = check_signed_template(&ts.signed) {
                errors.push(e);
            }
        }
        errors
    }
}

/// `{timestamp}` and `{body}` are the only placeholders, and `{body}` must be there.
fn check_signed_template(t: &str) -> Result<(), String> {
    let rest = t.replace("{timestamp}", "").replace("{body}", "");
    if rest.contains('{') || rest.contains('}') {
        return Err("timestamp.signed may only use {timestamp} and {body}".to_owned());
    }
    if !t.contains("{body}") {
        return Err("timestamp.signed must contain {body}".to_owned());
    }
    Ok(())
}

fn valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// A hook's per-hook limits (I6): its body size, its runs at once, its queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HookLimits {
    pub max_payload_bytes: u32,
    pub max_concurrent: u32,
    pub max_pending: u32,
    pub max_attempts: u32,
}

impl Default for HookLimits {
    fn default() -> Self {
        Self {
            max_payload_bytes: 1024 * 1024,
            max_concurrent: 4,
            max_pending: 100,
            max_attempts: 3,
        }
    }
}

impl HookLimits {
    pub fn problems(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.max_payload_bytes == 0 {
            errors.push("max_payload_bytes must be positive".to_owned());
        }
        if !(1..=64).contains(&self.max_concurrent) {
            errors.push("max_concurrent must be between 1 and 64".to_owned());
        }
        if !(1..=10_000).contains(&self.max_pending) {
            errors.push("max_pending must be between 1 and 10000".to_owned());
        }
        if !(1..=5).contains(&self.max_attempts) {
            errors.push("max_attempts must be between 1 and 5".to_owned());
        }
        errors
    }
}

/// What a trigger runs: the script, by slug, in its own scope. `None` once it was deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriggerTarget {
    pub script: Slug,
    pub scope: Scope,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HookDef {
    pub id: Uuid,
    pub slug: Slug,
    pub scope: Scope,
    pub description: Option<String>,
    pub target: Option<TriggerTarget>,
    pub verify: Verify,
    pub has_secret: bool,
    pub limits: HookLimits,
    pub enabled: bool,
    pub problems: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleDef {
    pub id: Uuid,
    pub slug: Slug,
    pub scope: Scope,
    pub description: Option<String>,
    pub target: Option<TriggerTarget>,
    pub args: Value,
    pub cron: String,
    pub timezone: String,
    pub enabled: bool,
    pub next_run_at: Option<DateTime<Utc>>,
    pub problems: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn github() -> Value {
        json!({
            "preset": "hmac", "header": "X-Hub-Signature-256", "algorithm": "sha256",
            "encoding": "hex", "prefix": "sha256=", "delivery_header": "X-GitHub-Delivery",
            "type_header": "X-GitHub-Event", "headers": ["User-Agent"]
        })
    }

    #[test]
    fn a_github_style_document_parses_and_lowercases() {
        let v: Verify = serde_json::from_value(github()).unwrap();
        let v = v.normalize().unwrap();
        assert_eq!(v.secret_headers(), vec!["x-hub-signature-256"]);
        assert_eq!(
            v.kept_headers(),
            vec!["user-agent", "x-github-delivery", "x-github-event"]
        );
    }

    #[test]
    fn the_signature_header_may_not_be_kept() {
        let mut doc = github();
        doc["headers"] = json!(["x-hub-signature-256"]);
        let v: Verify = serde_json::from_value(doc).unwrap();
        let errors = v.normalize().unwrap_err();
        assert!(errors[0].contains("authenticates"), "{errors:?}");
    }

    #[test]
    fn a_token_header_may_not_be_kept_either() {
        let v: Verify = serde_json::from_value(json!({
            "preset": "token", "header": "X-Gitlab-Token", "headers": ["x-gitlab-token"]
        }))
        .unwrap();
        assert!(v.normalize().is_err());
    }

    #[test]
    fn the_signed_template_takes_only_timestamp_and_body() {
        let doc = |signed: &str, window: u32| {
            json!({
                "preset": "hmac", "header": "x-slack-signature", "algorithm": "sha256",
                "encoding": "hex", "prefix": "v0=",
                "timestamp": {"header": "x-slack-request-timestamp", "window_secs": window,
                              "signed": signed}
            })
        };
        let ok: Verify = serde_json::from_value(doc("v0:{timestamp}:{body}", 300)).unwrap();
        assert!(ok.normalize().is_ok());
        for (signed, window) in [
            ("v0:{timestamp}:{secret}:{body}", 300),
            ("v0:{timestamp}", 300),
            ("v0:{timestamp}:{body}", 0),
            ("v0:{timestamp}:{body}", 7200),
        ] {
            let bad: Verify = serde_json::from_value(doc(signed, window)).unwrap();
            assert!(bad.normalize().is_err(), "{signed} / {window}");
        }
    }

    #[test]
    fn limits_are_bounded() {
        assert!(HookLimits::default().problems().is_empty());
        let bad = HookLimits {
            max_attempts: 9,
            max_concurrent: 0,
            ..HookLimits::default()
        };
        assert_eq!(bad.problems().len(), 2);
    }
}
