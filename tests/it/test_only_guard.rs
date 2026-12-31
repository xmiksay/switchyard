//! `OauthStore::issue_token_for_tests` issues a pair with no code and no user or grant check (a
//! disabled user gets one too). It is public only because `tests/it` is a crate of its own, so
//! `#[cfg(test)]` cannot hide it; this keeps every reference to it — a call, a path, a `use`, a
//! method value, split over lines or not — outside `src/`, apart from its one definition (#76).

const NAME: &str = "issue_token_for_tests";
const DEFINITION: &str = "pub async fn issue_token_for_tests(";

/// Byte offsets of `NAME` in `text` where it stands as a whole identifier.
fn identifier_at(text: &str) -> Vec<usize> {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(NAME)
        .map(|(at, _)| at)
        .filter(|&at| {
            let before = text[..at].chars().next_back();
            let after = text[at + NAME.len()..].chars().next();
            !before.is_some_and(is_ident) && !after.is_some_and(is_ident)
        })
        .collect()
}

#[test]
fn the_guard_sees_an_identifier_however_it_is_written() {
    assert_eq!(identifier_at("x.issue_token_for_tests\n(a)").len(), 1);
    assert_eq!(
        identifier_at("let f = OauthStore::issue_token_for_tests;").len(),
        1
    );
    assert!(identifier_at("issue_token_for_tests_v2 my_issue_token_for_tests").is_empty());
}

#[test]
fn no_code_in_src_references_the_test_only_issue() -> anyhow::Result<()> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let (mut references, mut definitions) = (Vec::new(), 0);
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
            let text = std::fs::read_to_string(&path)?;
            for at in identifier_at(&text) {
                let line_start = text[..at].rfind('\n').map_or(0, |n| n + 1);
                if text[line_start..].trim_start().starts_with(DEFINITION) {
                    definitions += 1;
                    continue;
                }
                let line = text[..at].matches('\n').count() + 1;
                references.push(format!("{}:{line}", path.display()));
            }
        }
    }
    assert_eq!(
        definitions, 1,
        "the one definition is where the guard expects it"
    );
    assert!(
        references.is_empty(),
        "{NAME} referenced from src/:\n{}",
        references.join("\n")
    );
    Ok(())
}
