//! A checkout URL with `{param}` placeholders (roadmap Fáze 10): one agent checks out whichever
//! repository its run names, e.g. `https://github.com/{owner}/{name}.git`.
//!
//! I5 holds statically: placeholders sit **only in the path** — the text before the first `{`
//! holds the whole origin and a `/` — so the origin the plan checks against the instance is the
//! template's own. Every placeholder is a declared param with a `pattern`, and its value must
//! also be a valid git ref (`[A-Za-z0-9._/-]`, no `..`, no leading `-`), so a GitLab subgroup
//! path `a/b/c` fits but a value cannot climb out of the path. After substitution the URL is
//! checked again and its origin must equal the template's (defence in depth); the runner checks
//! it once more.

use std::collections::BTreeMap;

use crate::exec::checkout::{check_url, valid_ref};

/// The placeholder names of `url`, in order; `Err` for an unbalanced brace or an empty or
/// non-identifier name.
pub fn placeholders(url: &str) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    let mut rest = url;
    while let Some(open) = rest.find(['{', '}']) {
        if rest.as_bytes()[open] == b'}' {
            return Err("checkout url has an unmatched '}'".into());
        }
        let after = &rest[open + 1..];
        let close = after.find('}').ok_or("checkout url has an unmatched '{'")?;
        let name = &after[..close];
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!(
                "checkout url placeholder {{{name}}} must name a param"
            ));
        }
        names.push(name.to_owned());
        rest = &after[close + 1..];
    }
    Ok(names)
}

/// `url` with every placeholder replaced by `value(name)`.
fn substitute(url: &str, value: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(url.len());
    let mut rest = url;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let close = after.find('}').unwrap_or(after.len());
        out.push_str(&value(&after[..close]));
        rest = after.get(close + 1..).unwrap_or("");
    }
    out.push_str(rest);
    out
}

/// The static rules of a checkout URL, template or not, for a package whose params are
/// `params` (name → has a pattern), as messages (empty: valid).
pub fn check(url: &str, params: &BTreeMap<String, bool>) -> Vec<String> {
    let names = match placeholders(url) {
        Ok(n) => n,
        Err(e) => return vec![e],
    };
    let mut errors = Vec::new();
    if let Some(first) = url.find('{') {
        let prefix = &url[..first];
        let in_path = prefix
            .split_once("://")
            .is_some_and(|(_, rest)| rest.contains('/'));
        if !in_path {
            errors.push("checkout url placeholders may only stand in the path".into());
        }
    }
    for name in &names {
        match params.get(name) {
            None => errors.push(format!(
                "checkout url names param {name:?}, which is not declared"
            )),
            Some(false) => errors.push(format!(
                "checkout url param {name:?} must have a pattern (its value becomes part of the url)"
            )),
            Some(true) => {}
        }
    }
    if let Err(e) = check_url(&substitute(url, |_| "x".to_owned())) {
        errors.push(e);
    }
    errors
}

/// Why a template could not be filled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FillError {
    /// The param has no value or its value is not a valid path segment.
    BadParam(String),
    /// The filled-in URL failed `check_url` or left the template's origin.
    BadUrl,
}

/// `url` with the run's param values (`params_env`) in place of its placeholders, checked again.
pub fn fill(url: &str, params_env: &BTreeMap<String, String>) -> Result<String, FillError> {
    let names = placeholders(url).map_err(|_| FillError::BadUrl)?;
    if names.is_empty() {
        return Ok(url.to_owned());
    }
    for name in &names {
        match params_env.get(name) {
            Some(v) if valid_ref(v) => {}
            _ => return Err(FillError::BadParam(name.clone())),
        }
    }
    let filled = substitute(url, |n| params_env.get(n).cloned().unwrap_or_default());
    let template_origin = check_url(&substitute(url, |_| "x".to_owned()))
        .map_err(|_| FillError::BadUrl)?
        .0;
    match check_url(&filled) {
        Ok((origin, _)) if origin == template_origin => Ok(filled),
        _ => Err(FillError::BadUrl),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> BTreeMap<String, bool> {
        BTreeMap::from([
            ("owner".to_owned(), true),
            ("name".to_owned(), true),
            ("free".to_owned(), false),
        ])
    }

    #[test]
    fn placeholders_stand_only_in_the_path_and_need_a_pattern() {
        let p = params();
        assert!(check("https://github.com/{owner}/{name}.git", &p).is_empty());
        assert!(check("https://github.com/x/y.git", &p).is_empty());
        let host = check("https://{owner}.example/x.git", &p);
        assert!(
            host.iter().any(|e| e.contains("only stand in the path")),
            "{host:?}"
        );
        let partial = check("https://git{owner}.example/x.git", &p);
        assert!(partial.iter().any(|e| e.contains("path")), "{partial:?}");
        let free = check("https://h.example/{free}.git", &p);
        assert!(free.iter().any(|e| e.contains("pattern")), "{free:?}");
        let nope = check("https://h.example/{nope}.git", &p);
        assert!(nope.iter().any(|e| e.contains("not declared")), "{nope:?}");
        assert!(!check("https://h.example/{owner", &p).is_empty());
        assert!(!check("https://h.example/owner}", &p).is_empty());
        assert!(!check("https://h.example/{}", &p).is_empty());
        assert!(!check("https://h.example/{a-b}", &p).is_empty());
    }

    #[test]
    fn values_are_filled_in_and_checked_again() {
        let env = |o: &str| {
            BTreeMap::from([
                ("owner".to_owned(), o.to_owned()),
                ("name".to_owned(), "repo".to_owned()),
            ])
        };
        let t = "https://gitlab.example/{owner}/{name}.git";
        assert_eq!(
            fill(t, &env("grp/sub")).as_deref(),
            Ok("https://gitlab.example/grp/sub/repo.git")
        );
        assert_eq!(
            fill(t, &env("../x")),
            Err(FillError::BadParam("owner".into()))
        );
        assert_eq!(
            fill(t, &env("-x")),
            Err(FillError::BadParam("owner".into()))
        );
        assert_eq!(
            fill(t, &env("a@b")),
            Err(FillError::BadParam("owner".into()))
        );
        assert_eq!(
            fill(t, &BTreeMap::new()),
            Err(FillError::BadParam("owner".into()))
        );
        // No placeholders: unchanged.
        assert_eq!(
            fill("https://h.example/r.git", &BTreeMap::new()).as_deref(),
            Ok("https://h.example/r.git")
        );
    }
}
