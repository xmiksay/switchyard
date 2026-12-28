//! Scope variables (roadmap Fáze 12): a secret `NAME = value` of the space or of one user's
//! personal space, like a CI/CD variable. The value is write-only — sealed in the database, never
//! returned by any API; it leaves the server only in a runner's `lease` frame, to the process of
//! a command or agent that names it in `vars`, and its output is masked against it. Not
//! versioned: the space's are `admin`'s and change at once, a personal one is its owner's.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::Scope;

/// The longest value, in bytes (it travels as an environment variable).
pub const MAX_VALUE_BYTES: usize = 32 * 1024;
/// The most variables one definition (or one setup step) may name.
pub const MAX_VARS: usize = 50;

/// A variable's metadata — everything about it but its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeVar {
    pub scope: Scope,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Who set the current value (`None`: that account is gone).
    pub updated_by: Option<Uuid>,
}

/// A variable's name: `[A-Z_][A-Z0-9_]*` and not reserved (the base environment, the shell's
/// own, `SY_*`, `LD_*`) — the rules of every command variable.
pub fn check_name(name: &str) -> Result<(), String> {
    crate::command::check::check_env_name(name)
}

/// A value: non-empty, no NUL (it becomes an environment variable), at most [`MAX_VALUE_BYTES`].
pub fn check_value(value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Err("value must not be empty".into());
    }
    if value.contains('\0') {
        return Err("value must not contain NUL".into());
    }
    if value.len() > MAX_VALUE_BYTES {
        return Err(format!("value is longer than {MAX_VALUE_BYTES} bytes"));
    }
    Ok(())
}

/// The names a definition lists in `vars`: valid, at most [`MAX_VARS`], each shadowing none of
/// `taken` (its params and static `env`). Messages, empty when valid.
pub fn check_names<'a>(
    what: &str,
    names: impl IntoIterator<Item = &'a String>,
    taken: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let mut errors = Vec::new();
    let mut count = 0;
    for name in names {
        count += 1;
        if let Err(e) = check_name(name) {
            errors.push(format!("{what}: {e}"));
        }
        if taken(name) {
            errors.push(format!(
                "{what}: variable {name:?} is also set by env or a param"
            ));
        }
    }
    if count > MAX_VARS {
        errors.push(format!("{what}: at most {MAX_VARS} variables"));
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_values() {
        assert!(check_name("GITHUB_TOKEN").is_ok());
        for bad in ["lower", "1X", "SY_X", "LD_PRELOAD", "PATH", ""] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
        assert!(check_value("x").is_ok());
        assert!(check_value("").is_err());
        assert!(check_value("a\0b").is_err());
        assert!(check_value(&"x".repeat(MAX_VALUE_BYTES + 1)).is_err());
    }

    #[test]
    fn listed_names_shadow_nothing() {
        let names = vec!["TOKEN".to_owned(), "REPO".to_owned(), "bad".to_owned()];
        let errors = check_names("vars", &names, &|n| n == "REPO");
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors.iter().any(|e| e.contains("\"REPO\" is also set")));
    }
}
