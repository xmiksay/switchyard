//! `login`'s unit tests, split out for the 400-line cap.

use super::*;
use crate::config::OidcConfig;

fn cfg() -> Config {
    Config {
        base_url: "http://test.local:8080".into(),
        ..Config::for_tests()
    }
}

fn cfg_with_oidc() -> Config {
    Config {
        oidc: Some(OidcConfig {
            issuer: "https://idp.example.com".into(),
            client_id: "client-1".into(),
            client_secret: Secret::from_raw("shh".into()),
            redirect_uri: "http://test.local:8080/login/oidc/callback".into(),
            perms_claim: "perms".into(),
            extra_scopes: Vec::new(),
            allowed_clients: Vec::new(),
            audiences: vec!["client-1".into()],
            tenant_id: None,
        }),
        ..cfg()
    }
}

#[test]
fn validate_next_accepts_a_same_site_path() {
    assert_eq!(validate_next(Some("/runs")), Some("/runs"));
}

#[test]
fn validate_next_rejects_protocol_relative() {
    assert_eq!(validate_next(Some("//evil.com")), None);
}

#[test]
fn validate_next_rejects_an_absolute_url() {
    assert_eq!(validate_next(Some("https://evil.com")), None);
}

#[test]
fn validate_next_rejects_backslash_trick_and_embedded_scheme() {
    assert_eq!(validate_next(Some("/\\evil.com")), None);
    assert_eq!(validate_next(Some("/x?y=http://evil.com")), None);
    assert_eq!(validate_next(Some("/\t/evil.com")), None);
    assert_eq!(validate_next(Some("/\n/evil.com")), None);
}

#[test]
fn validate_next_rejects_missing_or_relative() {
    assert_eq!(validate_next(None), None);
    assert_eq!(validate_next(Some("runs")), None);
}

#[test]
fn render_page_escapes_a_reflected_error_and_next() {
    let html = render_page(
        "/a\"onmouseover=alert(1)",
        Some("<script>steal()</script>"),
        None,
        true,
    );
    assert!(!html.contains("<script>steal()"));
    assert!(!html.contains(r#""onmouseover"#));
    assert!(html.contains("&lt;script&gt;"));
}

#[test]
fn render_page_omits_the_oidc_link_when_none() {
    let html = render_page("/runs", None, None, true);
    // The `.oidc-btn` rule lives in the linked stylesheet regardless; what must be absent
    // here is an element actually using it.
    assert!(!html.contains(r#"class="oidc-btn""#));
}

#[test]
fn render_page_shows_the_oidc_link_when_configured() {
    let html = render_page(
        "/runs",
        None,
        Some(&("idp.example.com".to_owned(), "/login/oidc/start".to_owned())),
        false,
    );
    assert!(
        !html.contains("<form"),
        "no password form unless SY_PASSWORD_LOGIN"
    );
    assert!(html.contains(r#"class="oidc-btn""#));
    assert!(html.contains("idp.example.com"));
    assert!(html.contains("/login/oidc/start"));
}

#[test]
fn get_login_renders_the_form() {
    let response = get_login(&cfg(), Some("/runs"), false);
    assert_eq!(response.status(), StatusCode::OK);
}

#[test]
fn get_login_offers_the_provider_when_configured() {
    let response = get_login(&cfg_with_oidc(), Some("/runs"), false);
    assert_eq!(response.status(), StatusCode::OK);
}

#[test]
fn provider_label_uses_the_issuer_host() {
    assert_eq!(
        provider_label("https://idp.example.com/"),
        "idp.example.com"
    );
}

#[test]
fn provider_label_falls_back_on_a_malformed_issuer() {
    assert_eq!(provider_label("not a url"), "identity provider");
}

#[test]
fn oidc_start_url_percent_encodes_next() {
    assert_eq!(
        oidc_start_url("/runs?x=1"),
        "/login/oidc/start?next=%2Fruns%3Fx%3D1"
    );
}

#[test]
fn login_form_debug_never_prints_the_password() {
    let form: LoginForm = serde_json::from_value(serde_json::json!({
        "email": "a@example.com",
        "password": "hunter2-plain",
    }))
    .expect("form");
    assert_eq!(form.password, Secret::for_tests("hunter2-plain"));
    assert!(!format!("{form:?}").contains("hunter2-plain"));
}
