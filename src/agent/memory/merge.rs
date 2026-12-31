//! Two runs wrote one memory from the same version (Rozhodnutí #65/7): the brief is the last
//! write's — the index stays clean — and the body keeps both, between merge markers, for the next
//! run or a person to resolve.

use uuid::Uuid;

use super::CONFLICT_OPEN;

/// `incoming`'s line 1 over both bodies. Both are valid memories (`parse`); equal bodies need no
/// markers (only the brief changed).
pub fn merge(stored: &str, incoming: &str, run_id: Uuid) -> String {
    let (_, stored_body) = split(stored);
    let (line, incoming_body) = split(incoming);
    if stored_body == incoming_body {
        return incoming.to_owned();
    }
    let trim = |b: &str| b.trim_end_matches(['\n', '\r']).to_owned();
    format!(
        "{line}\n{CONFLICT_OPEN}\n{}\n=======\n{}\n>>>>>>> run {run_id}\n",
        trim(stored_body),
        trim(incoming_body),
    )
}

/// Line 1 (without its `\r`) and the rest.
fn split(content: &str) -> (&str, &str) {
    let (line, body) = content.split_once('\n').unwrap_or((content, ""));
    (line.strip_suffix('\r').unwrap_or(line), body)
}

/// The body still holds a merge's opening marker.
pub fn has_conflict_markers(content: &str) -> bool {
    content.lines().any(|l| l.starts_with(CONFLICT_OPEN))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_bodies_under_the_last_brief() {
        let run = Uuid::nil();
        let merged = merge("# old\nkeep A\n", "# new\nkeep B\n", run);
        assert_eq!(
            merged,
            format!("# new\n<<<<<<< stored\nkeep A\n=======\nkeep B\n>>>>>>> run {run}\n")
        );
        assert!(has_conflict_markers(&merged));
        assert!(super::super::parse(&merged).is_ok());
    }

    #[test]
    fn equal_bodies_take_the_new_brief_without_markers() {
        let merged = merge("# old\nsame", "# new\nsame", Uuid::nil());
        assert_eq!(merged, "# new\nsame");
        assert!(!has_conflict_markers(&merged));
    }

    #[test]
    fn empty_bodies_and_crlf() {
        let merged = merge("# a", "# b\r\nnew", Uuid::nil());
        assert!(merged.starts_with("# b\n<<<<<<< stored\n\n=======\nnew\n"));
        assert!(!has_conflict_markers("# x\n  <<<<<<< stored"));
    }
}
