// I4 as a type-system property: `Secret` has no `Display` impl, so this must not compile.
fn show(secret: switchyard::secret::Secret) {
    let _ = secret;
    println!("{}", secret);
}

fn main() {}
