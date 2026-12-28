//! The pack shape of a command (roadmap Fáze 4) — split from `pack/mod.rs` to keep it under the
//! line cap. `vars` names scope variables (Fáze 12): never a value — that is set by a signed-in
//! human in the target scope.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A command parameter; its position is its place in `params`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackCommandParam {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enum_values: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Every value must match this regular expression in full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
}

/// No `deny_unknown_fields`: the API flattens this beside `slug` and `scope` (serde cannot
/// combine the two); a pack's own top level still refuses unknown sections.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackCommand {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Shell lines run as one `/bin/sh -e` script; params arrive as environment variables.
    pub script: Vec<String>,
    #[serde(default)]
    pub params: Vec<PackCommandParam>,
    /// Static environment — not a secret, it travels in the pack and every diff.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Scope variables (secrets of the command's own scope) the process receives, by name.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub vars: std::collections::BTreeSet<String>,
    /// Which runners may run it (mandatory, Rozhodnutí 6/O1).
    pub runner: PackRunner,
    /// Mandatory (Rozhodnutí 4/O4).
    pub max_duration_ms: u64,
    pub queue_ttl_ms: u64,
    #[serde(default = "default_max_output_bytes")]
    pub max_output_bytes: u32,
    /// Steps run in the workspace before the script (Fáze 7).
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        with = "serde_norway::with::singleton_map_recursive"
    )]
    pub setup: Vec<crate::model::SetupStep>,
    /// JSON Schema of the value written to `$SY_RESULT` (mandatory, Rozhodnutí 7/Q7).
    pub output_schema: Value,
    /// State keys read as variables and written through `$SY_STATE`.
    #[serde(default, skip_serializing_if = "crate::model::StateDecl::is_empty")]
    pub state: crate::model::StateDecl,
}

/// A command's runner selector: every label must be on the runner (none: any runner of the
/// command's scope). `image` sends it to a k8s Job of that image instead (Fáze 9); skipped when
/// absent, so a definition without one keeps its version hash.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackRunner {
    #[serde(default)]
    pub labels: std::collections::BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

fn default_max_output_bytes() -> u32 {
    65536
}

#[cfg(test)]
mod tests {
    use super::PackRunner;

    #[test]
    fn a_selector_without_an_image_serializes_as_before() {
        let plain = PackRunner {
            labels: ["linux".to_owned()].into(),
            image: None,
        };
        // The version hash is over this serialization: a definition without an image keeps it.
        assert_eq!(
            serde_json::to_string(&plain).unwrap(),
            r#"{"labels":["linux"]}"#
        );
        let boxed: PackRunner = serde_json::from_str(r#"{"image":"busybox:1.36"}"#).unwrap();
        assert_eq!(boxed.image.as_deref(), Some("busybox:1.36"));
        assert!(boxed.labels.is_empty());
        assert!(serde_json::from_str::<PackRunner>(r#"{"images":[]}"#).is_err());
    }
}
