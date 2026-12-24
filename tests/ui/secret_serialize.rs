// I4 as a type-system property: `Secret` has no `Serialize` impl, so this must not compile.
fn main() {
    let secret = switchyard::secret::Secret::load("SY_CRED_UI_TEST_SECRET_SERIALIZE").unwrap();
    let _ = serde_json::to_string(&secret);
}
