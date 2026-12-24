// I4 as a type-system property: `Secret` has no `Display` impl, so this must not compile.
fn main() {
    let secret = switchyard::secret::Secret::load("SY_CRED_UI_TEST_SECRET_DISPLAY").unwrap();
    println!("{}", secret);
}
