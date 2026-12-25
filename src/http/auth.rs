//! Attaches a ready credential ([`AppliedAuth`]) to an outgoing request — but only on a hop to the
//! origin it is bound to (I5). Minting it (a stored token, a client-credentials or a delegated
//! token) happens before `send`, in `runtime::credentials`; nothing here ever sees the credential
//! as anything but a sensitive `HeaderValue` or an opaque [`PathPrefix`] (I4).
//!
//! **A path prefix** (Rozhodnutí 5/O3, Telegram's `/bot<token>/…`) is spliced into the *wire* URL
//! only — the URL a request is planned, guarded, recorded and reported under never carries it:
//! [`AppliedAuth::wire_url`] builds the URL handed to the socket, [`AppliedAuth::clean_url`]
//! takes it back out of a redirect target, [`AppliedAuth::mask`] out of any error text.

use std::fmt;

use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use zeroize::Zeroizing;

use crate::model::Origin;

/// What is percent-encoded when a credential becomes one path segment: everything that would end
/// or split the segment, the escape character itself, and what `url` would otherwise re-encode.
const SEGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

/// A rendered credential path prefix (`/bot123:abc`). No `Display`, no `Serialize`; `Debug` is
/// redacted. Only [`crate::secret::Secret::into_path_prefix`] makes one.
pub struct PathPrefix {
    rendered: Zeroizing<String>,
    raw: Zeroizing<String>,
    template: String,
}

impl fmt::Debug for PathPrefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PathPrefix(<redacted>)")
    }
}

impl Clone for PathPrefix {
    fn clone(&self) -> Self {
        Self {
            rendered: self.rendered.clone(),
            raw: self.raw.clone(),
            template: self.template.clone(),
        }
    }
}

impl PathPrefix {
    /// `template` was already checked (`CredentialPlacement::path_template_problem`).
    pub(crate) fn render(template: &str, raw: Zeroizing<String>) -> Self {
        let encoded = Zeroizing::new(utf8_percent_encode(raw.as_str(), SEGMENT).to_string());
        Self {
            rendered: Zeroizing::new(template.replace("{token}", encoded.as_str())),
            raw,
            template: template.to_owned(),
        }
    }
}

/// Where the credential goes.
#[derive(Debug, Clone)]
pub enum Placement {
    /// A header; the value is always `set_sensitive(true)`.
    Header {
        name: ::http::HeaderName,
        value: ::http::HeaderValue,
    },
    PathPrefix(PathPrefix),
}

/// A credential, ready to send, valid for one origin.
#[derive(Debug, Clone)]
pub struct AppliedAuth {
    pub bound_origin: Origin,
    pub placement: Placement,
}

impl AppliedAuth {
    pub fn header(
        bound_origin: Origin,
        name: ::http::HeaderName,
        value: ::http::HeaderValue,
    ) -> Self {
        Self {
            bound_origin,
            placement: Placement::Header { name, value },
        }
    }

    fn binds(&self, url: &url::Url) -> bool {
        Origin::of(url).is_ok_and(|o| o == self.bound_origin)
    }

    /// The URL actually sent: `url` with the path prefix spliced in on a hop to the bound origin.
    pub fn wire_url(&self, url: &url::Url) -> url::Url {
        let mut wire = url.clone();
        if let Placement::PathPrefix(p) = &self.placement
            && self.binds(url)
        {
            wire.set_path(&format!("{}{}", p.rendered.as_str(), url.path()));
        }
        wire
    }

    /// `url` without the path prefix: a redirect target joined against the wire URL (or one an
    /// upstream echoed back) never carries the credential into the next hop's record.
    pub fn clean_url(&self, mut url: url::Url) -> url::Url {
        if let Placement::PathPrefix(p) = &self.placement
            && let Some(rest) = url.path().strip_prefix(p.rendered.as_str())
        {
            let rest = if rest.starts_with('/') {
                rest.to_owned()
            } else {
                format!("/{rest}")
            };
            url.set_path(&rest);
        }
        url
    }

    /// `message` with the path prefix (rendered or raw) replaced by its template.
    pub fn mask(&self, message: &str) -> String {
        match &self.placement {
            Placement::Header { .. } => message.to_owned(),
            Placement::PathPrefix(p) => {
                let mut out = message.replace(p.rendered.as_str(), &p.template);
                if !p.raw.is_empty() {
                    out = out.replace(p.raw.as_str(), "{token}");
                }
                out
            }
        }
    }
}

/// Inserts a header credential into `headers` when `url`'s origin is the one it is bound to. A
/// mismatch is not an error: it is exactly what a cross-origin redirect hop produces, and such a
/// hop must go out with **no** credential attached, silently. A path prefix is not a header.
pub fn apply(auth: &AppliedAuth, url: &url::Url, headers: &mut ::http::HeaderMap) {
    let Placement::Header { name, value } = &auth.placement else {
        return;
    };
    if !auth.binds(url) {
        return;
    }
    let mut value = value.clone();
    value.set_sensitive(true);
    headers.insert(name.clone(), value);
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
