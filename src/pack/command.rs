//! The pack shape of a command (roadmap Fáze 4) — split from `pack/mod.rs` to keep it under the
//! line cap. `env_from` names instances by slug: never a credential (the instance's
//! authorization is wired up by a signed-in human, I5).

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
    /// Variable -> instance slug (a `token` or `app` authorization) whose credential it gets.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env_from: BTreeMap<String, String>,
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
/// command's scope).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackRunner {
    #[serde(default)]
    pub labels: std::collections::BTreeSet<String>,
}

fn default_max_output_bytes() -> u32 {
    65536
}
