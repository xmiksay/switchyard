use super::*;

#[test]
fn hash_and_verify_roundtrip() {
    let hash = hash_password(&Secret::for_tests("correct horse battery staple")).unwrap();
    let parsed = PasswordHash::new(&hash).unwrap();
    assert!(
        Argon2::default()
            .verify_password(b"correct horse battery staple", &parsed)
            .is_ok()
    );
    assert!(
        Argon2::default()
            .verify_password(b"wrong password", &parsed)
            .is_err()
    );
}

#[test]
fn new_user_debug_never_prints_the_password() {
    let new = NewUser {
        email: "a@example.com".into(),
        password: Secret::for_tests("user-hunter2"),
        perms: vec!["member".into()],
    };
    let out = format!("{new:?}");
    assert!(!out.contains("hunter2"), "{out}");
    assert!(out.contains("a@example.com"));
}
