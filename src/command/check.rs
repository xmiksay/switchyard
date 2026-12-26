//! The static checks every command definition passes on every write (`pack::validate`, the
//! stores through it, `resolve` once more): a non-empty bounded script, parameters named like
//! environment variables that no other variable shadows, sane environment names, compilable
//! patterns, a valid runner selector and limits inside their bounds — and (Fáze 7) valid setup
//! steps, a valid `output_schema`, and declared state keys whose variables collide with nothing.

use std::collections::BTreeSet;

use crate::model::{CommandDef, ParamLocation, command_limits as limits};

/// Variables a command can never set or receive as a parameter: the base environment a runner
/// gives every process, the shell's own knobs, and the run's `SY_*` (`SY_RUN_ID`, `SY_COMMAND`).
const RESERVED: &[&str] = &[
    "PATH",
    "HOME",
    "TMPDIR",
    "LANG",
    "SHELL",
    "USER",
    "LOGNAME",
    "PWD",
    "OLDPWD",
    "IFS",
    "ENV",
    "BASH_ENV",
    "CDPATH",
    "PS4",
    "SHELLOPTS",
    "POSIXLY_CORRECT",
];

/// `[A-Za-z_][A-Za-z0-9_]*`: a parameter name, which is also its variable's name.
pub fn is_param_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A name no command variable may take (whatever its case for `SY_`/`LD_`).
pub fn is_reserved(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    RESERVED.contains(&upper.as_str()) || upper.starts_with("SY_") || upper.starts_with("LD_")
}

/// `[A-Z_][A-Z0-9_]*`, and never a reserved name.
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
    if is_reserved(name) {
        return Err(format!(
            "environment variable {name:?} is reserved (the base environment, the shell's own, \
             SY_* or LD_*)"
        ));
    }
    Ok(())
}

/// Every static rule a definition must satisfy, as messages (empty: valid).
pub fn check_def(def: &CommandDef) -> Vec<String> {
    let mut errors = Vec::new();
    if def.script.is_empty() {
        errors.push("script must have at least one line".to_owned());
    }
    if def.script.len() > limits::MAX_SCRIPT_LINES {
        errors.push(format!(
            "script has {} lines (at most {})",
            def.script.len(),
            limits::MAX_SCRIPT_LINES
        ));
    }
    for (i, line) in def.script.iter().enumerate() {
        if line.trim().is_empty() {
            errors.push(format!("script[{i}] is empty"));
        }
        if line.contains('\0') {
            errors.push(format!("script[{i}] contains NUL"));
        }
        if line.len() > limits::MAX_LINE_BYTES {
            errors.push(format!(
                "script[{i}] is longer than {} bytes",
                limits::MAX_LINE_BYTES
            ));
        }
    }

    let mut names = BTreeSet::new();
    for p in &def.params {
        let name = &p.param.name;
        if !is_param_name(name) {
            errors.push(format!("param {name:?} must match [A-Za-z_][A-Za-z0-9_]*"));
        } else if is_reserved(name) {
            errors.push(format!(
                "param {name:?} is a reserved variable name (the base environment, the \
                 shell's own, SY_* or LD_*)"
            ));
        }
        if !names.insert(name.as_str()) {
            errors.push(format!("param {name:?} is declared twice"));
        }
        if def.env.contains_key(name) || def.env_from.contains_key(name) {
            errors.push(format!(
                "param {name:?} has the name of an env or env_from variable"
            ));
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
    errors.extend(
        crate::model::runner::check_labels(&def.runner.labels)
            .into_iter()
            .chain(crate::model::runner::check_selector_image(
                &def.runner.labels,
                def.runner.image.as_deref(),
            ))
            .map(|e| format!("runner: {e}")),
    );
    if def.runner.image.is_some() && !def.scope.is_space() {
        errors.push(crate::model::runner::PERSONAL_IMAGE.to_owned());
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
    let params: std::collections::BTreeMap<String, bool> = def
        .params
        .iter()
        .map(|p| (p.param.name.clone(), p.pattern.is_some()))
        .collect();
    errors.extend(crate::setup::check(&def.setup, &params));
    if let Err(e) = crate::schema::output::check(&def.output_schema) {
        errors.push(e);
    }
    errors.extend(check_state(&def.state));
    errors
}

/// At most this many declared state keys (read and write together).
pub const MAX_STATE_KEYS: usize = 32;

/// Declared state keys: well-formed `ns/key`, and no two read keys naming one variable (a
/// variable can never collide with a param or `env`: those may not start with `SY_`).
pub fn check_state(state: &crate::model::StateDecl) -> Vec<String> {
    let mut errors = Vec::new();
    if state.read.len() + state.write.len() > MAX_STATE_KEYS {
        errors.push(format!("state declares more than {MAX_STATE_KEYS} keys"));
    }
    let mut vars = std::collections::BTreeMap::new();
    for key in state.read.iter().chain(state.write.iter()) {
        if crate::model::setup::split_state_key(key).is_none() {
            errors.push(format!(
                "state key {key:?} must be namespace/key (no '=', NUL or newline, each at most \
                 256 bytes)"
            ));
        }
    }
    for key in &state.read {
        let var = crate::model::setup::state_var(key);
        if let Some(other) = vars.insert(var.clone(), key) {
            errors.push(format!(
                "state keys {other:?} and {key:?} both arrive as {var}"
            ));
        }
    }
    errors
}

#[cfg(test)]
#[path = "check_tests.rs"]
pub(crate) mod tests;
