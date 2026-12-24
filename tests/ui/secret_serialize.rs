// I4 as a type-system property: `Secret` has no `Serialize` impl, so this must not compile.
fn leak(secret: switchyard::secret::Secret) {
    let _ = &secret;
    let _ = serde_json::to_string(&secret);
}

fn main() {}
