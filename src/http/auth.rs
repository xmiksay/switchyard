//! Attaches a ready credential header ([`AppliedAuth`]) to an outgoing request — but only on a hop
//! to the origin it is bound to (I5). Minting the header (a stored token, a client-credentials or
//! a delegated token) happens before `send`, in `runtime::credentials`; nothing here ever sees
//! the credential as anything but a sensitive `HeaderValue` (I4).

use crate::model::Origin;

/// A credential header, ready to send, valid for one origin.
#[derive(Debug, Clone)]
pub struct AppliedAuth {
    pub bound_origin: Origin,
    pub name: ::http::HeaderName,
    /// Always `set_sensitive(true)`.
    pub value: ::http::HeaderValue,
}

/// Inserts `auth` into `headers` when `url`'s origin is the one it is bound to. A mismatch is not
/// an error: it is exactly what a cross-origin redirect hop produces, and such a hop must go out
/// with **no** credential attached, silently.
pub fn apply(auth: &AppliedAuth, url: &url::Url, headers: &mut ::http::HeaderMap) {
    let Ok(origin) = Origin::of(url) else {
        return;
    };
    if origin != auth.bound_origin {
        return;
    }
    let mut value = auth.value.clone();
    value.set_sensitive(true);
    headers.insert(auth.name.clone(), value);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auth() -> AppliedAuth {
        let mut value = ::http::HeaderValue::from_static("Bearer sh-token");
        value.set_sensitive(true);
        AppliedAuth {
            bound_origin: "https://api.example.com".parse().expect("valid origin"),
            name: ::http::header::AUTHORIZATION,
            value,
        }
    }

    #[test]
    fn attaches_the_header_when_the_origin_matches() {
        let mut headers = ::http::HeaderMap::new();
        let url = url::Url::parse("https://api.example.com/x").expect("valid url");
        apply(&auth(), &url, &mut headers);
        let value = headers
            .get(::http::header::AUTHORIZATION)
            .expect("header set");
        assert_eq!(value.to_str().expect("ascii"), "Bearer sh-token");
        assert!(value.is_sensitive());
    }

    #[test]
    fn skips_silently_on_a_cross_origin_url() {
        let mut headers = ::http::HeaderMap::new();
        let url = url::Url::parse("https://evil.example.com/x").expect("valid url");
        apply(&auth(), &url, &mut headers);
        assert!(headers.get(::http::header::AUTHORIZATION).is_none());
    }
}
