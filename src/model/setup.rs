//! Setup steps (roadmap Fáze 7, design §4): what a runner does in a run's workspace before the
//! main process of a command or an agent — `checkout` a git ref (with an instance's credential)
//! and `run` shell lines (with the scope variables it names in `vars`). Shared by commands and agents, part of their versioned content (the
//! hash covers the URL, the ref and the instance). Serde is the pack and API shape; the static
//! rules are `setup::check`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// At most this many steps.
pub const MAX_STEPS: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupStep {
    Checkout(CheckoutStep),
    Run(RunStep),
}

/// A ref: a static name, or the value of one of the package's params (which must have a
/// `pattern`, and is checked once more by the runner).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum GitRef {
    Static(String),
    Param { param: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckoutStep {
    /// `https` (or `http` to loopback), no credentials, query or fragment. Its path may hold
    /// `{param}` placeholders (Fáze 10, `setup::url_template`); the origin is always static.
    pub url: String,
    #[serde(rename = "ref")]
    pub git_ref: GitRef,
    /// Relative to the workspace.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<u32>,
    /// An instance of the package's own scope with a `token`/`app` authorization whose origin
    /// is the URL's (I5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<String>,
    /// The basic-auth user next to the token (default `x-access-token`; GitLab: `oauth2`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunStep {
    pub script: Vec<String>,
    /// Relative to the workspace (default: the workspace).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cwd: String,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "super::string_map::env"
    )]
    pub env: BTreeMap<String, String>,
    /// Scope variables (Fáze 12) the step receives, by name — of the package's own scope.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub vars: std::collections::BTreeSet<String>,
    pub max_duration_ms: u64,
}

impl SetupStep {
    /// The instances the step's credentials come from.
    pub fn instances(&self) -> Vec<&str> {
        match self {
            SetupStep::Checkout(c) => c.auth.iter().map(String::as_str).collect(),
            SetupStep::Run(_) => Vec::new(),
        }
    }
}

/// The scope variables every `run` step of `steps` names.
pub fn setup_vars(steps: &[SetupStep]) -> std::collections::BTreeSet<String> {
    steps
        .iter()
        .flat_map(|s| match s {
            SetupStep::Run(r) => r.vars.iter().cloned().collect(),
            SetupStep::Checkout(_) => Vec::new(),
        })
        .collect()
}

/// The instances every step of `steps` uses, deduplicated.
pub fn setup_instances(steps: &[SetupStep]) -> std::collections::BTreeSet<String> {
    steps
        .iter()
        .flat_map(|s| s.instances())
        .map(str::to_owned)
        .collect()
}

/// A command's declared state keys (Rozhodnutí 7, variables): `read` keys arrive as
/// `SY_STATE_<NS>_<KEY>` environment variables, `write` keys may be set through `$SY_STATE`.
/// Each key is `namespace/key`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateDecl {
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub read: std::collections::BTreeSet<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub write: std::collections::BTreeSet<String>,
}

impl StateDecl {
    pub fn is_empty(&self) -> bool {
        self.read.is_empty() && self.write.is_empty()
    }
}

/// `ns/key` → `(ns, key)`: split at the first `/`; both non-empty, at most 256 bytes, no NUL,
/// newline or `=`.
pub fn split_state_key(full: &str) -> Option<(&str, &str)> {
    let (ns, key) = full.split_once('/')?;
    let ok = |s: &str| !s.is_empty() && s.len() <= 256 && !s.contains(['\0', '\n', '\r', '=']);
    (ok(ns) && ok(key)).then_some((ns, key))
}

/// The variable a read key arrives in: `SY_STATE_<NS>_<KEY>`, upper-cased, every other
/// character `_`.
pub fn state_var(full: &str) -> String {
    let mut out = String::from("SY_STATE_");
    for c in full.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_uppercase());
        } else {
            out.push('_');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_parse_from_yaml() {
        let yaml = r#"
- checkout: {url: "https://h/r.git", ref: {param: r}, path: app, auth: git}
- checkout: {url: "https://h/r.git", ref: main, path: b}
- run: {script: ["make"], cwd: app, max_duration_ms: 1000}
"#;
        let parse = |y: &str| -> Result<Vec<SetupStep>, serde_norway::Error> {
            serde_norway::with::singleton_map_recursive::deserialize(
                serde_norway::Deserializer::from_str(y),
            )
        };
        let steps = parse(yaml).unwrap();
        assert!(
            matches!(&steps[0], SetupStep::Checkout(c) if c.git_ref == GitRef::Param { param: "r".into() })
        );
        assert!(
            matches!(&steps[1], SetupStep::Checkout(c) if c.git_ref == GitRef::Static("main".into()))
        );
        assert_eq!(setup_instances(&steps).len(), 1);
        assert!(parse("- shell: {}").is_err());
        assert!(parse("- run: {script: [x], max_duration_ms: 1, extra: 1}").is_err());
    }

    #[test]
    fn state_keys_split_and_name_variables() {
        assert_eq!(split_state_key("ci/last-sha"), Some(("ci", "last-sha")));
        assert_eq!(split_state_key("ci/a/b"), Some(("ci", "a/b")));
        for bad in ["nokey", "/k", "ns/", "ns/a=b", "n\ns/k"] {
            assert_eq!(split_state_key(bad), None, "{bad}");
        }
        assert_eq!(state_var("ci/last-sha"), "SY_STATE_CI_LAST_SHA");
    }
}
