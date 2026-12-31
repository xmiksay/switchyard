//! `OauthStore::issue_token_for_tests` issues a pair with no code and no user or grant check (a
//! disabled user gets one too). It is public only because `tests/it` is a crate of its own, so
//! `#[cfg(test)]` cannot hide it; this keeps every caller outside `src/` (#76).

#[test]
fn no_code_in_src_issues_a_token_without_its_checks() -> anyhow::Result<()> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut callers = Vec::new();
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
                if line.contains("issue_token_for_tests(") && !line.contains("pub async fn") {
                    callers.push(format!("{}:{}", path.display(), n + 1));
                }
            }
        }
    }
    assert!(
        callers.is_empty(),
        "issue_token_for_tests called from src/:\n{}",
        callers.join("\n")
    );
    Ok(())
}
