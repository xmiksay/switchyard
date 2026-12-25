use super::*;

fn origin() -> Origin {
    "https://api.example.com".parse().expect("valid origin")
}

fn header_auth() -> AppliedAuth {
    let mut value = ::http::HeaderValue::from_static("Bearer sh-token");
    value.set_sensitive(true);
    AppliedAuth::header(origin(), ::http::header::AUTHORIZATION, value)
}

fn path_auth(token: &str) -> AppliedAuth {
    AppliedAuth {
        bound_origin: origin(),
        placement: Placement::PathPrefix(PathPrefix::render(
            "/bot{token}",
            Zeroizing::new(token.to_owned()),
        )),
    }
}

fn url(s: &str) -> url::Url {
    url::Url::parse(s).expect("valid url")
}

#[test]
fn attaches_the_header_when_the_origin_matches() {
    let mut headers = ::http::HeaderMap::new();
    apply(
        &header_auth(),
        &url("https://api.example.com/x"),
        &mut headers,
    );
    let value = headers
        .get(::http::header::AUTHORIZATION)
        .expect("header set");
    assert_eq!(value.to_str().expect("ascii"), "Bearer sh-token");
    assert!(value.is_sensitive());
}

#[test]
fn skips_silently_on_a_cross_origin_url() {
    let mut headers = ::http::HeaderMap::new();
    apply(
        &header_auth(),
        &url("https://evil.example.com/x"),
        &mut headers,
    );
    assert!(headers.get(::http::header::AUTHORIZATION).is_none());
}

#[test]
fn a_path_prefix_goes_only_into_the_wire_url_of_its_origin() {
    let auth = path_auth("123:abc");
    let clean = url("https://api.example.com/sendMessage?x=1");
    let wire = auth.wire_url(&clean);
    assert_eq!(
        wire.as_str(),
        "https://api.example.com/bot123:abc/sendMessage?x=1"
    );
    assert_eq!(auth.clean_url(wire), clean);
    let other = url("https://evil.example.com/sendMessage");
    assert_eq!(auth.wire_url(&other), other);
    // No header either.
    let mut headers = ::http::HeaderMap::new();
    apply(&auth, &clean, &mut headers);
    assert!(headers.is_empty());
}

#[test]
fn a_path_prefix_cannot_escape_its_segment() {
    let auth = path_auth("a/../b?c#d e");
    let wire = auth.wire_url(&url("https://api.example.com/getMe"));
    assert_eq!(wire.path(), "/bota%2F..%2Fb%3Fc%23d%20e/getMe");
    assert_eq!(wire.query(), None);
    assert_eq!(wire.fragment(), None);
}

#[test]
fn masking_replaces_the_rendered_and_the_raw_token() {
    let auth = path_auth("123:secret-token");
    let msg = "error sending request for url \
               (https://api.example.com/bot123:secret-token/getMe): 123:secret-token";
    let masked = auth.mask(msg);
    assert!(!masked.contains("secret-token"), "{masked}");
    assert!(masked.contains("/bot{token}/getMe"), "{masked}");
    assert_eq!(header_auth().mask(msg), msg);
}

#[test]
fn debug_never_prints_the_prefix() {
    let auth = path_auth("123:secret-token");
    assert!(!format!("{auth:?}").contains("secret-token"));
}
