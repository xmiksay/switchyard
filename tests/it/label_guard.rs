//! Decision labels in code comments are qualified (Fáze H): a bare `O2` meant different things in
//! different phases. A comment names `R<phase>/O2` (the phase's decision record, e.g. `R2c/O2`,
//! `R6/O2`), `§4/B1` (roadmap §4) or `identity/T0` — or says the reason in words instead.

#[test]
fn no_comment_in_src_carries_a_bare_decision_label() -> anyhow::Result<()> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let label = regex::Regex::new(r"\b[OBTQ]\d{1,2}\b")?;
    let mut bare = Vec::new();
    let mut dirs = vec![root];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            for (n, line) in std::fs::read_to_string(&path)?.lines().enumerate() {
                let Some(at) = line.find("//") else { continue };
                let comment = &line[at..];
                for m in label.find_iter(comment) {
                    // The regex crate has no look-behind: a label right after `/` is qualified.
                    if comment[..m.start()].ends_with('/') {
                        continue;
                    }
                    bare.push(format!("{}:{}: {}", path.display(), n + 1, m.as_str()));
                }
            }
        }
    }
    assert!(
        bare.is_empty(),
        "bare decision labels:\n{}",
        bare.join("\n")
    );
    Ok(())
}
