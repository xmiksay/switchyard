use super::*;
use serde_json::json;

fn test_cfg() -> OidcConfig {
    OidcConfig {
        issuer: "https://idp.example.com".into(),
        client_id: "client-1".into(),
        client_secret: Secret::from_raw("shh".into()),
        redirect_uri: "https://tools.example.com/login/oidc/callback".into(),
        perms_claim: "perms".into(),
        extra_scopes: vec!["api://switchyard/access".into()],
        allowed_clients: Vec::new(),
        audiences: vec!["client-1".into()],
        tenant_id: None,
    }
}

fn token(claims: Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256"}"#);
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
    format!("{header}.{payload}.sig")
}

fn valid() -> Value {
    json!({
        "iss": "https://idp.example.com",
        "aud": "client-1",
        "sub": "u-1",
        "exp": chrono::Utc::now().timestamp() + 300,
        "nonce": "n-1",
        "email": "a@example.com",
        "name": "Alice",
        "perms": ["member", "endpoint.crm.call"]
    })
}

#[test]
fn pkce_challenge_matches_the_rfc_7636_appendix_b_test_vector() {
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
}

#[test]
fn authorize_url_asks_for_offline_access_the_extra_scopes_and_a_nonce() {
    let discovery = Discovery {
        authorization_endpoint: "https://idp.example.com/authorize".into(),
        token_endpoint: "https://idp.example.com/token".into(),
    };
    let url = authorize_url(&discovery, &test_cfg(), "st", "ch", "nn", None, None).unwrap();
    let pairs: std::collections::BTreeMap<_, _> = url.query_pairs().collect();
    assert_eq!(
        pairs["scope"],
        "openid profile email offline_access api://switchyard/access"
    );
    assert_eq!(pairs["nonce"], "nn");
    assert_eq!(pairs["state"], "st");
    assert_eq!(pairs["code_challenge"], "ch");
    assert_eq!(pairs["code_challenge_method"], "S256");
}

#[test]
fn a_valid_id_token_yields_its_claims() {
    let claims = decode_id_token(&token(valid()), &test_cfg(), Some("n-1")).unwrap();
    assert_eq!(claims.subject, "u-1");
    assert_eq!(claims.email.as_deref(), Some("a@example.com"));
    assert_eq!(claims.perms, ["member", "endpoint.crm.call"]);
}

#[test]
fn every_validation_failure_is_refused() {
    let cfg = test_cfg();
    let mutate = |f: &dyn Fn(&mut Value)| {
        let mut v = valid();
        f(&mut v);
        decode_id_token(&token(v), &cfg, Some("n-1"))
    };
    assert!(mutate(&|v| v["iss"] = json!("https://evil.example.com")).is_err());
    assert!(mutate(&|v| v["aud"] = json!("other-client")).is_err());
    assert!(
        mutate(&|v| v["aud"] = json!(["client-1", "other"])).is_err(),
        "azp missing"
    );
    assert!(
        mutate(&|v| {
            v["aud"] = json!(["client-1", "other"]);
            v["azp"] = json!("client-1");
        })
        .is_ok()
    );
    assert!(
        mutate(&|v| v["azp"] = json!("other-client")).is_err(),
        "single aud with a foreign azp"
    );
    assert!(
        mutate(&|v| {
            v["aud"] = json!(["client-1", "other"]);
            v["azp"] = json!("other");
        })
        .is_err()
    );
    assert!(mutate(&|v| v["azp"] = json!("client-1")).is_ok());
    assert!(mutate(&|v| v["exp"] = json!(chrono::Utc::now().timestamp() - 1)).is_err());
    assert!(mutate(&|v| v["nonce"] = json!("replayed")).is_err());
    assert!(
        mutate(&|v| {
            v.as_object_mut().unwrap().remove("nonce");
        })
        .is_err()
    );
    assert!(mutate(&|v| v["sub"] = json!("")).is_err());
    assert!(decode_id_token("not.a-jwt", &cfg, None).is_err());
}

#[test]
fn nonce_is_only_checked_when_expected_and_perms_tolerate_shapes() {
    let cfg = test_cfg();
    let mut v = valid();
    v.as_object_mut().unwrap().remove("nonce");
    v["perms"] = json!("member");
    let claims = decode_id_token(&token(v.clone()), &cfg, None).unwrap();
    assert_eq!(claims.perms, ["member"]);
    v.as_object_mut().unwrap().remove("perms");
    assert!(
        decode_id_token(&token(v), &cfg, None)
            .unwrap()
            .perms
            .is_empty()
    );
}

#[test]
fn discovery_with_plain_http_endpoints_is_refused() {
    let d = |auth: &str, token: &str| Discovery {
        authorization_endpoint: auth.into(),
        token_endpoint: token.into(),
    };
    assert!(
        d("https://idp.example.com/a", "https://idp.example.com/t")
            .ensure_tls()
            .is_ok()
    );
    assert!(
        d("http://127.0.0.1:9/a", "http://127.0.0.1:9/t")
            .ensure_tls()
            .is_ok()
    );
    let e = d("https://idp.example.com/a", "http://idp.example.com/t")
        .ensure_tls()
        .unwrap_err();
    assert!(e.to_string().contains("token_endpoint"), "{e}");
    assert!(
        d("http://idp.example.com/a", "https://idp.example.com/t")
            .ensure_tls()
            .is_err()
    );
}
