use super::*;

fn key_b64(byte: u8) -> String {
    B64.encode([byte; KEY_LEN])
}

fn aad(row_id: Uuid) -> Aad<'static> {
    Aad {
        table: "grants",
        column: "refresh_token",
        row_id,
    }
}

fn reveal(secret: Secret) -> String {
    secret.0.as_str().to_owned()
}

#[test]
fn seal_then_open_roundtrips() {
    let ring = Keyring::for_tests();
    let row = Uuid::new_v4();
    let sealed = ring
        .seal(&aad(row), &Secret::from_raw("hunter2".into()))
        .unwrap();
    assert_eq!(sealed.kid, "test");
    assert!(!sealed.ct.contains("hunter2"));
    assert_eq!(reveal(ring.open(&aad(row), &sealed).unwrap()), "hunter2");
}

#[test]
fn two_seals_of_the_same_value_differ() {
    let ring = Keyring::for_tests();
    let row = Uuid::new_v4();
    let s = Secret::from_raw("x".into());
    assert_ne!(
        ring.seal(&aad(row), &s).unwrap(),
        ring.seal(&aad(row), &s).unwrap()
    );
}

#[test]
fn a_different_row_table_or_column_fails_to_open() {
    let ring = Keyring::for_tests();
    let row = Uuid::new_v4();
    let sealed = ring.seal(&aad(row), &Secret::from_raw("v".into())).unwrap();
    let other_row = aad(Uuid::new_v4());
    let other_table = Aad {
        table: "authorizations",
        ..aad(row)
    };
    let other_column = Aad {
        column: "credential_value",
        ..aad(row)
    };
    for wrong in [other_row, other_table, other_column] {
        assert_eq!(
            ring.open(&wrong, &sealed).unwrap_err(),
            CryptoError::Decrypt
        );
    }
}

#[test]
fn tampered_ciphertext_fails_to_open() {
    let ring = Keyring::for_tests();
    let row = Uuid::new_v4();
    let mut sealed = ring.seal(&aad(row), &Secret::from_raw("v".into())).unwrap();
    let mut ct = B64.decode(&sealed.ct).unwrap();
    ct[0] ^= 1;
    sealed.ct = B64.encode(ct);
    assert_eq!(
        ring.open(&aad(row), &sealed).unwrap_err(),
        CryptoError::Decrypt
    );
}

#[test]
fn unknown_kid_is_reported() {
    let ring = Keyring::for_tests();
    let row = Uuid::new_v4();
    let mut sealed = ring.seal(&aad(row), &Secret::from_raw("v".into())).unwrap();
    sealed.kid = "gone".into();
    assert_eq!(
        ring.open(&aad(row), &sealed).unwrap_err(),
        CryptoError::UnknownKid("gone".into())
    );
}

#[test]
fn an_old_key_still_opens_after_a_new_one_is_added() {
    let old = Keyring::parse(&format!("k1:{}", key_b64(1))).unwrap();
    let row = Uuid::new_v4();
    let sealed = old.seal(&aad(row), &Secret::from_raw("v".into())).unwrap();
    let rotated = Keyring::parse(&format!("k2:{},k1:{}", key_b64(2), key_b64(1))).unwrap();
    assert_eq!(rotated.active_kid(), "k2");
    assert_eq!(reveal(rotated.open(&aad(row), &sealed).unwrap()), "v");
    let resealed = rotated
        .seal(&aad(row), &Secret::from_raw("v".into()))
        .unwrap();
    assert_eq!(resealed.kid, "k2");
}

#[test]
fn parse_rejects_bad_specs() {
    assert_eq!(Keyring::parse("").unwrap_err(), KeyringError::Empty);
    assert_eq!(Keyring::parse(" , ").unwrap_err(), KeyringError::Empty);
    assert_eq!(
        Keyring::parse("nokey").unwrap_err(),
        KeyringError::Malformed(0)
    );
    assert_eq!(
        Keyring::parse(&format!("bad kid:{}", key_b64(1))).unwrap_err(),
        KeyringError::BadKid(0)
    );
    assert_eq!(
        Keyring::parse("k:AAAA").unwrap_err(),
        KeyringError::BadKey(0)
    );
    assert_eq!(
        Keyring::parse("k:!!notbase64").unwrap_err(),
        KeyringError::BadKey(0)
    );
    assert_eq!(
        Keyring::parse(&format!("k:{},k:{}", key_b64(1), key_b64(2))).unwrap_err(),
        KeyringError::DuplicateKid(1)
    );
}

/// Issue #35: a swapped entry must not print the master key (nor the kid) at startup.
#[test]
fn parse_errors_never_echo_entry_text() {
    let key = B64.encode(*b"RECOGNISABLE-MASTER-KEY-32-BYTES");
    let unpadded = key.trim_end_matches('=').replace(['+', '/'], "A");
    let cases = [
        (format!("{key}:k1"), KeyringError::BadKid(0)),
        (
            format!("k0:{},{key}:k1", key_b64(1)),
            KeyringError::BadKid(1),
        ),
        // An unpadded key passes the key-id check, so the key error must not echo it either.
        (format!("{unpadded}:k1"), KeyringError::BadKey(0)),
        (
            format!("{unpadded}:{},{unpadded}:{}", key_b64(1), key_b64(2)),
            KeyringError::DuplicateKid(1),
        ),
    ];
    for (spec, expected) in cases {
        let err = Keyring::parse(&spec).unwrap_err();
        assert_eq!(err, expected);
        for rendered in [err.to_string(), format!("{err:?}")] {
            for leaked in [
                key.as_str(),
                key.trim_end_matches('='),
                unpadded.as_str(),
                "k1",
            ] {
                assert!(!rendered.contains(leaked), "{rendered:?} leaks {leaked:?}");
            }
        }
    }
}

#[test]
fn debug_prints_only_kids() {
    let ring = Keyring::parse(&format!("k1:{}", key_b64(9))).unwrap();
    let rendered = format!("{ring:?}");
    assert!(rendered.contains("k1"));
    assert!(!rendered.contains(&key_b64(9)));
}

#[test]
fn test_secret_keys_parse_to_the_test_keyring() {
    let parsed = Keyring::parse(super::super::TEST_SECRET_KEYS).unwrap();
    let row = Uuid::new_v4();
    let sealed = Keyring::for_tests()
        .seal(&aad(row), &Secret::from_raw("v".into()))
        .unwrap();
    assert_eq!(reveal(parsed.open(&aad(row), &sealed).unwrap()), "v");
}
