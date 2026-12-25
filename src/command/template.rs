//! The argv template (T2) and the static checks every command definition passes on every write
//! (`pack::validate`, the stores through it): `argv[0]` a literal absolute normalized path,
//! placeholders naming declared params, a `string_array` only as a whole element, sane
//! environment names, compilable patterns and limits inside their bounds.

use std::collections::BTreeSet;

use crate::model::{CommandDef, ParamLocation, ParamType, command_limits as limits};

/// One piece of an argv element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    Literal(String),
    Param(String),
}

/// Splits `element` into literal text and `{name}` placeholders. `{{` and `}}` are a literal
/// brace; any other brace is an error, so a typo never silently becomes literal text.
pub fn parse_element(element: &str) -> Result<Vec<Segment>, String> {
    let mut out = Vec::new();
    let mut literal = String::new();
    let mut chars = element.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                literal.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                literal.push('}');
            }
            '{' => {
                let mut name = String::new();
                let mut closed = false;
                for n in chars.by_ref() {
                    if n == '}' {
                        closed = true;
                        break;
                    }
                    name.push(n);
                }
                if !closed || !is_param_name(&name) {
                    return Err(format!(
                        "argv element {element:?}: `{{` must open a placeholder `{{name}}` \
                         (write `{{{{` for a literal brace)"
                    ));
                }
                if !literal.is_empty() {
                    out.push(Segment::Literal(std::mem::take(&mut literal)));
                }
                out.push(Segment::Param(name));
            }
            '}' => {
                return Err(format!(
                    "argv element {element:?}: unmatched `}}` (write `}}}}` for a literal brace)"
                ));
            }
            c => literal.push(c),
        }
    }
    if !literal.is_empty() || out.is_empty() {
        out.push(Segment::Literal(literal));
    }
    Ok(out)
}

/// `[A-Za-z_][A-Za-z0-9_]*`: a parameter name a placeholder can name.
pub fn is_param_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `[A-Z_][A-Z0-9_]*`, and never the dynamic loader's `LD_*`.
pub fn check_env_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_uppercase() || c == '_')
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    if !ok {
        return Err(format!(
            "environment variable {name:?} must match [A-Z_][A-Z0-9_]*"
        ));
    }
    if name.starts_with("LD_") {
        return Err(format!(
            "environment variable {name:?}: LD_* (the dynamic loader's) cannot be set"
        ));
    }
    Ok(())
}

/// `argv[0]`: absolute, normalized (no empty, `.` or `..` component, no trailing slash), no
/// placeholder and no NUL. There is no `PATH` lookup, ever.
pub fn check_program(program: &str) -> Result<(), String> {
    let bad = |why: &str| Err(format!("argv[0] {program:?} {why}"));
    if program.contains('\0') {
        return bad("contains NUL");
    }
    if program.contains('{') || program.contains('}') {
        return bad("must be a literal path, not a template");
    }
    let Some(rest) = program.strip_prefix('/') else {
        return bad("must be an absolute path");
    };
    if rest.is_empty()
        || rest
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..")
    {
        return bad("must be a normalized path (no `//`, `.`, `..` or trailing `/`)");
    }
    Ok(())
}

/// Every static rule a definition must satisfy, as messages (empty: valid).
pub fn check_def(def: &CommandDef) -> Vec<String> {
    let mut errors = Vec::new();
    match def.argv.first() {
        None => errors.push("argv must name a program".to_owned()),
        Some(program) => {
            if let Err(e) = check_program(program) {
                errors.push(e);
            }
        }
    }
    if def.argv.len() > limits::MAX_ARGV_ELEMENTS {
        errors.push(format!(
            "argv has {} elements (at most {})",
            def.argv.len(),
            limits::MAX_ARGV_ELEMENTS
        ));
    }

    let mut names = BTreeSet::new();
    for p in &def.params {
        let name = &p.param.name;
        if !is_param_name(name) {
            errors.push(format!("param {name:?} must match [A-Za-z_][A-Za-z0-9_]*"));
        }
        if !names.insert(name.as_str()) {
            errors.push(format!("param {name:?} is declared twice"));
        }
        if p.param.location != ParamLocation::Local || p.param.fixed.is_some() {
            errors.push(format!("param {name:?} must be local and not fixed"));
        }
        if let Some(pattern) = &p.pattern
            && let Err(e) = regex::Regex::new(pattern)
        {
            errors.push(format!("param {name:?} pattern: {e}"));
        }
    }

    let mut used = BTreeSet::new();
    for (i, element) in def.argv.iter().enumerate().skip(1) {
        if element.contains('\0') {
            errors.push(format!("argv[{i}] contains NUL"));
            continue;
        }
        let segments = match parse_element(element) {
            Ok(s) => s,
            Err(e) => {
                errors.push(e);
                continue;
            }
        };
        for seg in &segments {
            let Segment::Param(name) = seg else { continue };
            used.insert(name.clone());
            let Some(p) = def.params.iter().find(|p| &p.param.name == name) else {
                errors.push(format!("argv[{i}] names {{{name}}}, which is not a param"));
                continue;
            };
            if p.param.ty == ParamType::StringArray && segments.len() != 1 {
                errors.push(format!(
                    "argv[{i}]: string_array param {name:?} must be a whole element"
                ));
            }
        }
    }
    for p in &def.params {
        if !used.contains(&p.param.name) {
            errors.push(format!(
                "param {:?} is not used in argv (a command has no other input)",
                p.param.name
            ));
        }
    }

    for (name, value) in &def.env {
        if let Err(e) = check_env_name(name) {
            errors.push(e);
        }
        if value.contains('\0') {
            errors.push(format!("env {name:?} contains NUL"));
        }
        if def.env_from.contains_key(name) {
            errors.push(format!("env {name:?} is also set by env_from"));
        }
    }
    for name in def.env_from.keys() {
        if let Err(e) = check_env_name(name) {
            errors.push(e);
        }
    }

    if !(limits::MIN_DURATION..=limits::MAX_DURATION).contains(&def.max_duration) {
        errors.push(format!(
            "max_duration must be between {} s and {} s",
            limits::MIN_DURATION.as_secs(),
            limits::MAX_DURATION.as_secs()
        ));
    }
    if !(limits::MIN_DURATION..=limits::MAX_QUEUE_TTL).contains(&def.queue_ttl) {
        errors.push(format!(
            "queue_ttl must be between {} s and {} s",
            limits::MIN_DURATION.as_secs(),
            limits::MAX_QUEUE_TTL.as_secs()
        ));
    }
    if !(limits::MIN_OUTPUT_BYTES..=limits::MAX_OUTPUT_BYTES).contains(&def.max_output_bytes) {
        errors.push(format!(
            "max_output_bytes must be between {} and {}",
            limits::MIN_OUTPUT_BYTES,
            limits::MAX_OUTPUT_BYTES
        ));
    }
    errors
}

#[cfg(test)]
#[path = "template_tests.rs"]
pub(crate) mod tests;
