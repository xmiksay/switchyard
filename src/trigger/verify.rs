//! Verifying a hook delivery against its [`Verify`] document and secret (roadmap Fáze 3): an HMAC
//! over the **raw** body bytes (optionally a signed timestamp within a window, either way), or a
//! shared token in a header. Every comparison is constant-time; a failure says only which kind of
//! check failed, never a computed value.

use base64::Engine as _;
use chrono::{DateTime, Utc};
use hmac::{Hmac, KeyInit, Mac};
use http::HeaderMap;
use sha2::{Digest, Sha256, Sha512};

use crate::model::Verify;
use crate::model::trigger::{HmacAlgorithm, HmacSpec, Preset, SignatureEncoding, TokenSpec};

/// Why a delivery was not accepted. Logged (with the hook), never sent back: the intake answers
/// every one of them with the same `401`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VerifyError {
    #[error("the signature or token header is missing")]
    MissingHeader,
    #[error("the signature is not valid {0}")]
    BadEncoding(&'static str),
    #[error("the signature or token does not match")]
    Mismatch,
    #[error("the timestamp header is missing or not unix seconds")]
    BadTimestamp,
    #[error("the timestamp is outside the window")]
    Stale,
}

/// Checks one delivery. `headers` are the request's, `body` its raw bytes.
pub fn verify(
    spec: &Verify,
    secret: &[u8],
    headers: &HeaderMap,
    body: &[u8],
    now: DateTime<Utc>,
) -> Result<(), VerifyError> {
    match &spec.preset {
        Preset::Hmac(h) => verify_hmac(h, secret, headers, body, now),
        Preset::Token(t) => verify_token(t, secret, headers),
    }
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
}

fn verify_hmac(
    spec: &HmacSpec,
    secret: &[u8],
    headers: &HeaderMap,
    body: &[u8],
    now: DateTime<Utc>,
) -> Result<(), VerifyError> {
    let raw = header(headers, &spec.header).ok_or(VerifyError::MissingHeader)?;
    let encoded = raw
        .strip_prefix(spec.prefix.as_str())
        .ok_or(VerifyError::Mismatch)?;
    let signature = match spec.encoding {
        SignatureEncoding::Hex => decode_hex(encoded).ok_or(VerifyError::BadEncoding("hex"))?,
        SignatureEncoding::Base64 => base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|_| VerifyError::BadEncoding("base64"))?,
    };
    let message = match &spec.timestamp {
        None => body.to_vec(),
        Some(ts) => {
            let value = header(headers, &ts.header).ok_or(VerifyError::BadTimestamp)?;
            let at: i64 = value.parse().map_err(|_| VerifyError::BadTimestamp)?;
            if (now.timestamp() - at).unsigned_abs() > u64::from(ts.window_secs) {
                return Err(VerifyError::Stale);
            }
            signed_message(&ts.signed, value, body)
        }
    };
    let ok = match spec.algorithm {
        HmacAlgorithm::Sha256 => mac_matches::<Hmac<Sha256>>(secret, &message, &signature),
        HmacAlgorithm::Sha512 => mac_matches::<Hmac<Sha512>>(secret, &message, &signature),
    };
    if ok {
        Ok(())
    } else {
        Err(VerifyError::Mismatch)
    }
}

/// `{timestamp}` and `{body}` substituted into `template`, as bytes (the body need not be the
/// template's text encoding — it is spliced in raw).
fn signed_message(template: &str, timestamp: &str, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(template.len() + body.len());
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        out.extend_from_slice(&rest.as_bytes()[..i]);
        let tail = &rest[i..];
        if let Some(after) = tail.strip_prefix("{timestamp}") {
            out.extend_from_slice(timestamp.as_bytes());
            rest = after;
        } else if let Some(after) = tail.strip_prefix("{body}") {
            out.extend_from_slice(body);
            rest = after;
        } else {
            out.push(b'{');
            rest = &tail[1..];
        }
    }
    out.extend_from_slice(rest.as_bytes());
    out
}

fn mac_matches<M: Mac + KeyInit>(secret: &[u8], message: &[u8], signature: &[u8]) -> bool {
    let Ok(mut mac) = <M as KeyInit>::new_from_slice(secret) else {
        return false;
    };
    mac.update(message);
    mac.verify_slice(signature).is_ok()
}

fn verify_token(spec: &TokenSpec, secret: &[u8], headers: &HeaderMap) -> Result<(), VerifyError> {
    let raw = header(headers, &spec.header).ok_or(VerifyError::MissingHeader)?;
    let presented = raw
        .strip_prefix(spec.prefix.as_str())
        .ok_or(VerifyError::Mismatch)?;
    // Hashing first makes the comparison length-independent: a token of another length takes
    // the same time to refuse.
    let (a, b) = (Sha256::digest(presented.as_bytes()), Sha256::digest(secret));
    let diff = a
        .iter()
        .zip(b.iter())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y));
    if diff == 0 {
        Ok(())
    } else {
        Err(VerifyError::Mismatch)
    }
}

fn decode_hex(s: &str) -> Option<Vec<u8>> {
    let (pairs, rest) = s.as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    let nibble = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    };
    pairs
        .iter()
        .map(|[hi, lo]| Some((nibble(*hi)? << 4) | nibble(*lo)?))
        .collect()
}

/// The lower-case hex HMAC-SHA256 of `message` — what a sender computes; for tests and docs.
#[doc(hidden)]
pub fn sign_hex_sha256(secret: &[u8], message: &[u8]) -> String {
    let Ok(mut mac) = <Hmac<Sha256> as KeyInit>::new_from_slice(secret) else {
        return String::new();
    };
    mac.update(message);
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
#[path = "verify_tests.rs"]
mod tests;
