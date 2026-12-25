//! Runners (roadmap Fáze 6): who runs a command's process. A command names the runners it may
//! run on by labels ([`RunnerSelector`]); a [`Runner`] is a registered daemon of one scope with
//! the labels the server gave it. Pure data: the protocol is `runner::protocol`, matching
//! `runner::placement`.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::Scope;

/// At most this many labels on a runner or a selector.
pub const MAX_LABELS: usize = 32;

/// `[a-z0-9][a-z0-9._-]{0,31}`.
pub fn check_label(label: &str) -> Result<(), String> {
    let mut chars = label.chars();
    let ok = label.len() <= 32
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "label {label:?} must match [a-z0-9][a-z0-9._-]{{0,31}}"
        ))
    }
}

/// Every problem of a label set, as messages (empty: valid).
pub fn check_labels(labels: &BTreeSet<String>) -> Vec<String> {
    let mut errors: Vec<String> = labels.iter().filter_map(|l| check_label(l).err()).collect();
    if labels.len() > MAX_LABELS {
        errors.push(format!("at most {MAX_LABELS} labels"));
    }
    errors
}

/// Where a command may run: any runner of the command's scope carrying every one of these labels
/// (an empty set: any runner of that scope). Mandatory on every command (Rozhodnutí 6/O1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunnerSelector {
    pub labels: BTreeSet<String>,
}

/// A registered runner as the API shows it (never its token).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runner {
    pub id: Uuid,
    pub name: String,
    pub scope: Scope,
    pub labels: BTreeSet<String>,
    /// The first characters of its token, so a human can tell tokens apart.
    pub token_prefix: String,
    pub token_expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: Option<DateTime<Utc>>,
    /// `{runner_version, hostname, capacity}` of its last `hello`.
    pub last_hello: Option<serde_json::Value>,
}

impl Runner {
    pub fn usable(&self, now: DateTime<Utc>) -> bool {
        self.revoked_at.is_none() && self.token_expires_at.is_none_or(|e| e > now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_checked() {
        for ok in ["a", "linux", "x86_64", "gpu.big", "0-9", &"a".repeat(32)] {
            assert!(check_label(ok).is_ok(), "{ok}");
        }
        for bad in ["", "A", "-a", ".a", "a b", "á", &"a".repeat(33)] {
            assert!(check_label(bad).is_err(), "{bad}");
        }
        let many: BTreeSet<String> = (0..33).map(|i| format!("l{i}")).collect();
        assert_eq!(check_labels(&many).len(), 1);
    }
}
