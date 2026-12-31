//! Credential material that cannot be formatted.
//!
//! I4 restated: "a credential has no path to a `String` that reaches a model-visible surface."
//! [`Secret`] makes that a compile-time property rather than a discipline to remember: it has no
//! `Debug` (a hand-written one prints only `Secret(<redacted>)`), no `Display`, no `Serialize`,
//! and no `Deref<Target = str>` — there is no expression that turns a `Secret` into a `String`
//! or `&str` by accident. Every exit is deliberate, `pub(crate)` and named for its one use.
//! Three go toward the network and write straight into a value with no `Display` — an
//! `http::HeaderValue` marked `set_sensitive(true)`, so even `http`'s own `Debug` for a
//! `HeaderMap` redacts it downstream (see `http::redact` for the rest of I4), or a
//! `http::PathPrefix`: [`Secret::into_header_value`] for an instance's token,
//! [`Secret::into_basic_auth_header`] for a client secret at a token endpoint and
//! [`Secret::into_path_prefix`] for a token in the path. The others yield the raw value to a
//! single consumer: [`Secret::expose_for_token_request`] (a refresh token, an OBO assertion, an
//! RFC 8693 subject token or a PKCE verifier going into a token-endpoint form body),
//! [`Secret::serialize_into_flow_cookie`] (that PKCE verifier into the OIDC flow cookie), [`Secret::expose_for_process`]
//! (a command's or agent's environment and the output mask), [`Secret::expose_for_connection`]
//! (`DATABASE_URL` to the driver), [`Secret::expose_for_hashing`] (a local password into its KDF,
//! a presented token, code or PKCE verifier into its digest) and [`Secret::expose_for_signature`]
//! (an HMAC key or the token a presented one is compared against); [`Secret::is_empty`] and
//! [`Secret::len`] reveal only the value's shape. Persistence has no exit at all:
//! [`SecretBackend::seal`] encrypts inside this module, so a stored secret never becomes a `String`.
//!
//! A `Secret` *is* `Deserialize` (from a plain string): a request body or form that carries a
//! credential holds it as a `Secret` once it is deserialized, so the body's derived `Debug`
//! cannot print it (#61). Reading one in is no exit — nothing here reads it back out. It is no
//! zeroizing guarantee for what came before: the raw request bytes axum buffered and serde's
//! intermediate string are dropped without being zeroed. Only input types take one: a pack or a
//! control-plane type never holds a `Secret` (I4: neither carries a credential at all), which
//! `tests/it/secret_guard.rs` checks.
//!
//! `tests/ui/` holds the `trybuild` compile-fail cases that pin this down:
//! `format!("{}", secret)` and `serde_json::to_string(&secret)` must not compile.

mod backend;
mod keyring;

pub use backend::SecretBackend;
pub use keyring::{Aad, CryptoError, Keyring, KeyringError, Sealed};

/// `SY_SECRET_KEYS` for tests: the same publicly known key as [`Keyring::for_tests`].
#[doc(hidden)]
pub const TEST_SECRET_KEYS: &str = "test:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";

use std::fmt;

/// What `client_secret_basic` encodes: everything but the unreserved characters.
const BASIC_AUTH_ENCODE: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use serde::{Deserialize, Deserializer, Serialize};
use zeroize::Zeroizing;

/// A credential value, read either from the environment or from the row that stores it. See the
/// module docs for what's deliberately *not* implemented on this type. `Clone` is safe to derive:
/// it duplicates the wrapped `Zeroizing<String>` (each copy still zeroizes its own memory on
/// drop) without adding any new way to read the value out as a plain `String`.
///
/// `PartialEq`/`Eq` compare the wrapped values directly, and deliberately not in constant time:
/// they exist so [`crate::model::Authorization`] can stay comparable for definition diffing, and
/// both sides of any comparison here are already in this process's memory. This is not an
/// authentication primitive and must never be used as one.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(Zeroizing<String>);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Secret::from_raw)
    }
}

/// Errors from rendering a credential. Model-visible, so `thiserror` + `Serialize`, and never
/// carrying the credential's own value — only a fact about its shape.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum CredError {
    #[error("credential value cannot be represented as an HTTP header value")]
    InvalidHeaderValue,
    #[error("the path prefix template is not usable: {0}")]
    InvalidPathPrefix(&'static str),
}

/// Whether a presented token equals the expected one, in constant time and independent of either
/// length: both are hashed first, so a token of another length takes as long to refuse. For
/// authentication (a hook's `token` preset, `/metrics`), unlike [`Secret`]'s `PartialEq`.
pub fn ct_eq_hashed(presented: &[u8], expected: &[u8]) -> bool {
    use sha2::{Digest, Sha256};
    let (a, b) = (Sha256::digest(presented), Sha256::digest(expected));
    a.iter()
        .zip(b.iter())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

impl Secret {
    /// Wraps an already-obtained value — one a caller resolved through its own testable
    /// env-lookup indirection (like `config::Config::from_lookup`), one opened out of a sealed
    /// column by [`crate::store`], or a token a token endpoint just issued. `pub(crate)`: outside
    /// the crate a `Secret` comes only from deserializing an input (a request body) or
    /// [`Secret::for_tests`], and nothing anywhere reads one back out again.
    pub(crate) fn from_raw(value: String) -> Secret {
        Secret(Zeroizing::new(value))
    }

    /// A secret built from a literal — for tests only (`exec`'s, a scope variable's).
    #[doc(hidden)]
    pub fn for_tests(value: &str) -> Secret {
        Secret::from_raw(value.to_owned())
    }

    /// A token as a form field of a token request (a refresh token, an OBO assertion, an RFC 8693
    /// subject token) — a request body has no sensitive-marking mechanism, so this is the one
    /// exit that yields a `&str`. Only token-request builders (`server::oidc`,
    /// `credential::exchange`) call it.
    pub(crate) fn expose_for_token_request(&self) -> &str {
        self.0.as_str()
    }

    /// A raw credential handed to a command's process through its environment, and the bytes
    /// its output is masked against (roadmap Fáze 4, the I4 exception of design §12) — only
    /// `exec`, `command::output`, `agent::runtime::claude_code` (the passthrough of the
    /// daemon's Claude login) and a scope variable's checks on save (`server::api::vars`) read
    /// it, and none ever formats it.
    pub(crate) fn expose_for_process(&self) -> &str {
        self.0.as_str()
    }

    /// A connection string with credentials (`DATABASE_URL`) handed to the database driver, or to
    /// `config::redact_db_url` for a log line — never stored back as a `String`.
    pub(crate) fn expose_for_connection(&self) -> &str {
        self.0.as_str()
    }

    /// A local password going into its KDF (`store::user`), or a presented OAuth code, refresh
    /// token or PKCE verifier going into the sha256 it is looked up or checked by
    /// (`store::oauth`, `server::oauth`) — only the digest is kept or compared.
    pub(crate) fn expose_for_hashing(&self) -> &[u8] {
        self.0.as_bytes()
    }

    /// Whether the value is empty — a fact about its shape, not the value.
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The value's length in bytes — a fact about its shape, not the value (a local password's
    /// minimum length, `cli::user`).
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// Writes the value into the OIDC flow cookie (`server::login_oidc::FlowState`): a PKCE
    /// verifier that has to come back with the provider's callback, in an `HttpOnly` cookie
    /// scoped to `/login/oidc`. The one serializing exit — `Secret` itself has no `Serialize`.
    pub(crate) fn serialize_into_flow_cookie<S: serde::Serializer>(
        secret: &Secret,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(secret.0.as_str())
    }

    /// Why run output masking does not find the value (`command::output::unmasked_reason`, #72:
    /// under eight bytes, or a number), `None` when it does — a fact about its shape, not the
    /// value (a scope variable's save warning, `server::api::vars`).
    pub(crate) fn unmasked_reason(&self) -> Option<crate::command::output::Unmasked> {
        crate::command::output::unmasked_reason(self.0.as_bytes())
    }

    /// A shared secret as the HMAC key or the token to compare against — a hook's (Fáze 3,
    /// `trigger::verify`) or `SY_METRICS_TOKEN` (`server::health`); nothing computed from it
    /// leaves the server.
    pub(crate) fn expose_for_signature(&self) -> &[u8] {
        self.0.as_bytes()
    }

    /// Renders `template` into a sensitive `http::HeaderValue` with
    /// the credential substituted in.
    ///
    /// `{token}` is replaced by the credential wherever it appears; a template with no `{token}`
    /// is treated as a literal prefix, so both `"Bearer {token}"` and `"Bearer "` produce the
    /// same header. Both spellings exist in the wild here — the field's own doc and every test
    /// fixture used the placeholder form while the code treated it as a prefix, which would have
    /// rendered `Bearer {token}<credential>` for anyone who followed the documentation.
    ///
    /// The substitution happens *inside* this type and its result goes straight into a sensitive
    /// `HeaderValue`, so the credential never becomes a `String` a caller can hold (I4).
    pub(crate) fn into_header_value(
        self,
        template: &str,
    ) -> Result<::http::HeaderValue, CredError> {
        const PLACEHOLDER: &str = "{token}";
        let rendered = if template.contains(PLACEHOLDER) {
            template.replace(PLACEHOLDER, self.0.as_str())
        } else {
            format!("{template}{}", self.0.as_str())
        };
        let mut value =
            ::http::HeaderValue::from_str(&rendered).map_err(|_| CredError::InvalidHeaderValue)?;
        value.set_sensitive(true);
        Ok(value)
    }

    /// Renders a path-prefix template (`/bot{token}`, Rozhodnutí 5/O3) with the credential
    /// percent-encoded as one path segment, straight into a [`crate::http::PathPrefix`] — which,
    /// like a sensitive header value, has no `Display` and only ever reaches the wire URL.
    pub(crate) fn into_path_prefix(
        self,
        template: &str,
    ) -> Result<crate::http::PathPrefix, CredError> {
        if let Some(problem) = crate::model::CredentialPlacement::path_template_problem(template) {
            return Err(CredError::InvalidPathPrefix(problem));
        }
        Ok(crate::http::PathPrefix::render(template, self.0))
    }

    /// Renders `Basic base64(client_id:secret)` (RFC 6749 §2.3.1, `client_secret_basic`)
    /// directly into a sensitive `Authorization` header value — `server::oidc`'s token-exchange
    /// authentication. Chosen over `client_secret_post` (the secret as a form field) because a
    /// header value has an established sensitive-marking mechanism here
    /// ([`::http::HeaderValue::set_sensitive`]); a request body does not. `client_id` is not
    /// itself secret, only ever this method's other half. Both halves are form-urlencoded first,
    /// as §2.3.1 requires, so a `:`, `+` or `%` in either survives a server that decodes them.
    pub(crate) fn into_basic_auth_header(
        self,
        client_id: &str,
    ) -> Result<::http::HeaderValue, CredError> {
        let enc = |s: &str| percent_encoding::utf8_percent_encode(s, BASIC_AUTH_ENCODE).to_string();
        let raw = format!("{}:{}", enc(client_id), enc(self.0.as_str()));
        let encoded = BASE64_STANDARD.encode(raw.as_bytes());
        let mut value = ::http::HeaderValue::from_str(&format!("Basic {encoded}"))
            .map_err(|_| CredError::InvalidHeaderValue)?;
        value.set_sensitive(true);
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_prints_the_value() {
        let secret = Secret::from_raw("should-never-appear".to_owned());
        let rendered = format!("{secret:?}");
        assert_eq!(rendered, "Secret(<redacted>)");
        assert!(!rendered.contains("should-never-appear"));
    }

    #[test]
    fn deserializes_from_a_plain_string_and_stays_redacted() {
        let secret: Secret = serde_json::from_str("\"from-a-body\"").expect("a string");
        assert_eq!(secret, Secret::for_tests("from-a-body"));
        assert!(!format!("{secret:?}").contains("from-a-body"));
    }

    #[test]
    fn its_shape_is_its_byte_length_and_emptiness() {
        assert_eq!(Secret::for_tests("pässword").len(), 9);
        assert!(Secret::for_tests("").is_empty());
    }

    #[test]
    fn into_header_value_marks_the_value_sensitive() {
        let header = Secret::from_raw("x".to_owned())
            .into_header_value("")
            .expect("valid header");
        assert!(header.is_sensitive());
    }

    #[test]
    fn a_token_placeholder_is_substituted_not_appended() {
        let secret = Secret::from_raw("s3cr3t".to_owned());
        let header = secret
            .into_header_value("Bearer {token}")
            .expect("valid header");
        assert_eq!(header.to_str().expect("ascii"), "Bearer s3cr3t");
    }

    #[test]
    fn a_template_without_a_placeholder_is_a_prefix() {
        let secret = Secret::from_raw("s3cr3t".to_owned());
        let header = secret.into_header_value("Bearer ").expect("valid header");
        assert_eq!(header.to_str().expect("ascii"), "Bearer s3cr3t");
    }

    #[test]
    fn a_placeholder_can_sit_mid_template() {
        let secret = Secret::from_raw("k".to_owned());
        let header = secret
            .into_header_value("token={token}; v=1")
            .expect("valid header");
        assert_eq!(header.to_str().expect("ascii"), "token=k; v=1");
    }

    #[test]
    fn basic_auth_header_encodes_client_id_and_secret_and_is_sensitive() {
        let secret = Secret::from_raw("s3cr3t".to_owned());
        let header = secret
            .into_basic_auth_header("client-1")
            .expect("valid header");
        assert!(header.is_sensitive());
        let expected = format!("Basic {}", BASE64_STANDARD.encode(b"client-1:s3cr3t"));
        assert_eq!(header.to_str().expect("ascii"), expected);
    }

    #[test]
    fn basic_auth_header_form_encodes_reserved_characters() {
        let header = Secret::from_raw("a+b%c:d~e".to_owned())
            .into_basic_auth_header("app:1")
            .expect("valid header");
        let expected = format!(
            "Basic {}",
            BASE64_STANDARD.encode(b"app%3A1:a%2Bb%25c%3Ad~e")
        );
        assert_eq!(header.to_str().expect("ascii"), expected);
    }

    #[test]
    fn ct_eq_hashed_compares_whole_values() {
        assert!(ct_eq_hashed(b"tok", b"tok"));
        assert!(!ct_eq_hashed(b"tok", b"to"));
        assert!(!ct_eq_hashed(b"", b"tok"));
    }

    #[test]
    fn into_header_value_rejects_a_value_with_control_bytes() {
        let err = Secret::from_raw("line1\nline2".to_owned())
            .into_header_value("")
            .unwrap_err();
        assert_eq!(err, CredError::InvalidHeaderValue);
    }
}
