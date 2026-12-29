use super::*;
use std::collections::HashMap;

/// `SY_SECRET_KEYS` is required everywhere, so every lookup carries the test key unless the
/// test names the variable itself.
fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
    let mut map: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    map.entry("SY_SECRET_KEYS".into())
        .or_insert_with(|| crate::secret::TEST_SECRET_KEYS.into());
    move |k| map.get(k).cloned()
}

#[test]
fn secret_keys_are_required_and_validated() {
    let missing = Config::from_lookup(lookup(&[
        ("DATABASE_URL", "postgres://x/y"),
        ("SY_SECRET_KEYS", ""),
    ]));
    assert!(missing.unwrap_err().to_string().contains("SY_SECRET_KEYS"));
    let bad = Config::from_lookup(lookup(&[
        ("DATABASE_URL", "postgres://x/y"),
        ("SY_SECRET_KEYS", "k1:short"),
    ]));
    assert!(format!("{:#}", bad.unwrap_err()).contains("32 bytes"));
    let ok = Config::from_lookup(lookup(&[("DATABASE_URL", "postgres://x/y")])).unwrap();
    assert_eq!(ok.keyring.active_kid(), "test");
}

#[test]
fn database_url_is_required() {
    assert!(Config::from_lookup(lookup(&[])).is_err());
}

#[test]
fn defaults_apply_and_base_url_is_derived() {
    let c = Config::from_lookup(lookup(&[("DATABASE_URL", "postgres://x/y")])).unwrap();
    assert_eq!(c.port, 8080);
    assert_eq!(c.base_url, "http://127.0.0.1:8080");
    assert_eq!(c.retention_days, 30);
    assert!(!c.allow_loopback_upstream);
}

#[test]
fn empty_value_falls_back_but_garbage_errors() {
    let ok = Config::from_lookup(lookup(&[
        ("DATABASE_URL", "postgres://x/y"),
        ("SY_PORT", "  "),
    ]));
    assert_eq!(ok.unwrap().port, 8080);
    let bad = Config::from_lookup(lookup(&[
        ("DATABASE_URL", "postgres://x/y"),
        ("SY_PORT", "eighty"),
    ]));
    assert!(bad.unwrap_err().to_string().contains("SY_PORT"));
}

#[test]
fn base_url_loses_its_trailing_slash() {
    let c = Config::from_lookup(lookup(&[
        ("DATABASE_URL", "postgres://x/y"),
        ("SY_BASE_URL", "https://tools.example.com/"),
    ]))
    .unwrap();
    assert_eq!(c.base_url, "https://tools.example.com");
}

#[test]
fn base_url_must_carry_a_scheme() {
    let e = Config::from_lookup(lookup(&[
        ("DATABASE_URL", "postgres://x/y"),
        ("SY_BASE_URL", "tools.example.com"),
    ]));
    assert!(e.unwrap_err().to_string().contains("SY_BASE_URL"));
}

#[test]
fn password_login_is_off_by_default_and_perms_ttl_defaults_to_a_week() {
    let c = Config::from_lookup(lookup(&[("DATABASE_URL", "postgres://x/y")])).unwrap();
    assert!(!c.password_login);
    assert!(!c.approval_four_eyes, "four eyes is off by default");
    assert_eq!(c.perms_ttl, Duration::from_secs(7 * 24 * 3600));
    let c = Config::from_lookup(lookup(&[
        ("DATABASE_URL", "postgres://x/y"),
        ("SY_PASSWORD_LOGIN", "true"),
        ("SY_PERMS_TTL_HOURS", "2"),
    ]))
    .unwrap();
    assert!(c.password_login);
    assert_eq!(c.perms_ttl, Duration::from_secs(2 * 3600));
}

#[test]
fn oidc_perms_claim_and_extra_scopes() {
    let base = [
        ("DATABASE_URL", "postgres://x/y"),
        ("SY_OIDC_ISSUER", "https://idp.example.com"),
        ("SY_OIDC_CLIENT_ID", "abc"),
        ("SY_OIDC_CLIENT_SECRET", "s"),
    ];
    let oidc = Config::from_lookup(lookup(&base)).unwrap().oidc.unwrap();
    assert_eq!(oidc.perms_claim, "perms");
    assert!(oidc.extra_scopes.is_empty());
    let mut with = base.to_vec();
    with.push(("SY_OIDC_PERMS_CLAIM", "roles"));
    with.push(("SY_OIDC_EXTRA_SCOPES", " api://switchyard/access  other "));
    let oidc = Config::from_lookup(lookup(&with)).unwrap().oidc.unwrap();
    assert_eq!(oidc.perms_claim, "roles");
    assert_eq!(oidc.extra_scopes, ["api://switchyard/access", "other"]);
}

#[test]
fn oidc_is_none_when_unconfigured() {
    let c = Config::from_lookup(lookup(&[("DATABASE_URL", "postgres://x/y")])).unwrap();
    assert!(c.oidc.is_none());
}

#[test]
fn oidc_requires_all_three_vars_together() {
    let e = Config::from_lookup(lookup(&[
        ("DATABASE_URL", "postgres://x/y"),
        ("SY_OIDC_ISSUER", "https://idp.example.com"),
        ("SY_OIDC_CLIENT_ID", "abc"),
    ]));
    assert!(e.is_err());
}

#[test]
fn oidc_configures_and_derives_the_redirect_uri() {
    let c = Config::from_lookup(lookup(&[
        ("DATABASE_URL", "postgres://x/y"),
        ("SY_BASE_URL", "https://tools.example.com"),
        ("SY_OIDC_ISSUER", "https://idp.example.com/"),
        ("SY_OIDC_CLIENT_ID", "abc"),
        ("SY_OIDC_CLIENT_SECRET", "shh"),
    ]))
    .unwrap();
    let oidc = c.oidc.expect("oidc configured");
    assert_eq!(oidc.issuer, "https://idp.example.com");
    assert_eq!(oidc.client_id, "abc");
    assert_eq!(
        oidc.redirect_uri,
        "https://tools.example.com/login/oidc/callback"
    );
}

#[test]
fn oidc_issuer_must_carry_a_scheme() {
    let e = Config::from_lookup(lookup(&[
        ("DATABASE_URL", "postgres://x/y"),
        ("SY_OIDC_ISSUER", "idp.example.com"),
        ("SY_OIDC_CLIENT_ID", "abc"),
        ("SY_OIDC_CLIENT_SECRET", "shh"),
    ]));
    assert!(e.unwrap_err().to_string().contains("SY_OIDC_ISSUER"));
}

#[test]
fn raw_token_settings_parse_with_defaults() {
    let base = [
        ("DATABASE_URL", "postgres://x/y"),
        ("SY_OIDC_ISSUER", "https://idp.example.com"),
        ("SY_OIDC_CLIENT_ID", "sy"),
        ("SY_OIDC_CLIENT_SECRET", "s"),
    ];
    let c = Config::from_lookup(lookup(&base)).unwrap();
    let oidc = c.oidc.unwrap();
    assert!(oidc.allowed_clients.is_empty(), "raw tokens off by default");
    assert_eq!(oidc.audiences, vec!["sy".to_owned()]);
    assert_eq!(oidc.tenant_id, None);

    let mut more = base.to_vec();
    more.extend([
        ("SY_OIDC_ALLOWED_CLIENTS", "claude, cli ,"),
        ("SY_OIDC_AUDIENCES", "api://switchyard,sy"),
        ("SY_OIDC_TENANT_ID", "t1"),
        ("SY_FEDERATED_TOKEN_FILE", "/var/run/token"),
    ]);
    let c = Config::from_lookup(lookup(&more)).unwrap();
    let oidc = c.oidc.clone().unwrap();
    assert_eq!(
        oidc.allowed_clients,
        vec!["claude".to_owned(), "cli".to_owned()]
    );
    assert_eq!(
        oidc.audiences,
        vec!["api://switchyard".to_owned(), "sy".to_owned()]
    );
    assert_eq!(oidc.tenant_id.as_deref(), Some("t1"));
    assert_eq!(
        c.federated_token_file,
        Some(std::path::PathBuf::from("/var/run/token"))
    );
}

#[test]
fn state_limits_default_parse_and_reject_garbage() {
    let c = Config::from_lookup(lookup(&[("DATABASE_URL", "postgres://x/y")])).unwrap();
    assert_eq!(c.state, StateLimits::default());

    let c = Config::from_lookup(lookup(&[
        ("DATABASE_URL", "postgres://x/y"),
        ("SY_STATE_MAX_VALUE_BYTES", "1024"),
        ("SY_STATE_MAX_KEYS", "50"),
        ("SY_STATE_MAX_COMPARES", "3"),
    ]))
    .unwrap();
    assert_eq!(
        c.state,
        StateLimits {
            max_value_bytes: 1024,
            max_keys: 50,
            max_compares: 3,
        }
    );

    for key in [
        "SY_STATE_MAX_VALUE_BYTES",
        "SY_STATE_MAX_KEYS",
        "SY_STATE_MAX_COMPARES",
    ] {
        let bad = Config::from_lookup(lookup(&[("DATABASE_URL", "postgres://x/y"), (key, "lots")]));
        assert!(bad.unwrap_err().to_string().contains(key), "{key}");
    }
}

#[test]
fn oidc_issuer_must_be_https_unless_loopback() {
    let with_issuer = |issuer: &str| {
        Config::from_lookup(lookup(&[
            ("DATABASE_URL", "postgres://x/y"),
            ("SY_OIDC_ISSUER", issuer),
            ("SY_OIDC_CLIENT_ID", "abc"),
            ("SY_OIDC_CLIENT_SECRET", "shh"),
        ]))
    };
    let e = with_issuer("http://idp.example.com").unwrap_err();
    assert!(e.to_string().contains("https"), "{e}");
    for ok in [
        "https://idp.example.com",
        "http://127.0.0.1:9000",
        "http://localhost:9000",
        "http://[::1]:9000",
    ] {
        assert!(with_issuer(ok).is_ok(), "{ok} should be accepted");
    }
}

#[test]
fn four_eyes_parses() {
    let c = Config::from_lookup(lookup(&[
        ("DATABASE_URL", "postgres://x/y"),
        ("SY_SECRET_KEYS", crate::secret::TEST_SECRET_KEYS),
        ("SY_APPROVAL_FOUR_EYES", "true"),
    ]))
    .unwrap();
    assert!(c.approval_four_eyes);
}

#[test]
fn a_zero_run_max_duration_is_refused() {
    let e = Config::from_lookup(lookup(&[
        ("DATABASE_URL", "postgres://x/y"),
        ("SY_RUN_MAX_DURATION", "0"),
    ]))
    .unwrap_err();
    assert!(e.to_string().contains("SY_RUN_MAX_DURATION"), "{e}");
    let c = Config::from_lookup(lookup(&[
        ("DATABASE_URL", "postgres://x/y"),
        ("SY_RUN_MAX_DURATION", "1"),
    ]))
    .unwrap();
    assert_eq!(c.run_max_duration, Duration::from_secs(1));
}

#[test]
fn the_old_retention_variables_are_refused() {
    for old in ["SY_RUN_RETENTION_DAYS", "SY_TRIGGER_RETENTION_DAYS"] {
        let e = Config::from_lookup(lookup(&[("DATABASE_URL", "postgres://x/y"), (old, "0")]))
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(
            e.contains(old) && e.contains("SY_RETENTION_DAYS"),
            "{old}: {e:?}"
        );
    }
    let c = Config::from_lookup(lookup(&[
        ("DATABASE_URL", "postgres://x/y"),
        ("SY_RETENTION_DAYS", "0"),
    ]))
    .unwrap();
    assert_eq!(c.retention_days, 0);
}

#[test]
fn debug_never_prints_a_secret() {
    let c = Config::from_lookup(lookup(&[
        ("DATABASE_URL", "postgres://sy:db-hunter2@h:5432/sy"),
        ("SY_OIDC_ISSUER", "https://idp.example.com"),
        ("SY_OIDC_CLIENT_ID", "sy"),
        ("SY_OIDC_CLIENT_SECRET", "oidc-hunter2"),
        ("SY_METRICS_TOKEN", "metrics-hunter2"),
    ]))
    .unwrap();
    let all = format!("{c:?}");
    let oidc = format!("{:?}", c.oidc.as_ref().unwrap());
    for out in [&all, &oidc] {
        assert!(!out.contains("hunter2"), "{out}");
    }
    assert!(all.contains("Secret(<redacted>)"));
    assert_eq!(
        c.database_url.expose_for_connection(),
        "postgres://sy:db-hunter2@h:5432/sy"
    );
}

#[test]
fn credentials_in_a_logged_url_are_refused() {
    let oidc = [("SY_OIDC_CLIENT_ID", "sy"), ("SY_OIDC_CLIENT_SECRET", "s")];
    for (key, value, extra) in [
        ("SY_BASE_URL", "https://u:hunter2@sy.example.com", &[][..]),
        (
            "SY_BASE_URL",
            "https://u:pa/hunter2@sy.example.com",
            &[][..],
        ),
        (
            "SY_BASE_URL",
            "https://u:pa?hunter2@sy.example.com",
            &[][..],
        ),
        (
            "SY_BASE_URL",
            "https://u:pa#hunter2@sy.example.com",
            &[][..],
        ),
        ("SY_BASE_URL", "hunter2.example.com", &[][..]),
        ("SY_OIDC_ISSUER", "http://hunter2.example.com", &oidc[..]),
        (
            "SY_OIDC_ISSUER",
            "https://u:pa/hunter2@idp.example.com",
            &oidc[..],
        ),
        (
            "SY_OIDC_ISSUER",
            "https://u:hunter2@idp.example.com",
            &oidc[..],
        ),
    ] {
        let mut pairs = vec![("DATABASE_URL", "postgres://x/y"), (key, value)];
        pairs.extend_from_slice(extra);
        let e = format!("{:#}", Config::from_lookup(lookup(&pairs)).err().unwrap());
        assert!(e.contains(key) && !e.contains("hunter2"), "{e}");
    }
}
