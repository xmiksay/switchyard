use super::*;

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
