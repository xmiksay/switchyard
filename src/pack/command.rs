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
    /// A value may start its argv element with `-`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_dash: bool,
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
    /// `argv[0]` a literal absolute path, then literals and `{param}` templates.
    pub argv: Vec<String>,
    #[serde(default)]
    pub params: Vec<PackCommandParam>,
    /// Static environment — not a secret, it travels in the pack and every diff.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Variable -> instance slug (a `token` or `app` authorization) whose credential it gets.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env_from: BTreeMap<String, String>,
    /// Mandatory (Rozhodnutí 4/O4).
    pub max_duration_ms: u64,
    pub queue_ttl_ms: u64,
    #[serde(default = "default_max_output_bytes")]
    pub max_output_bytes: u32,
}

/// The pack carries a command or names one (an endpoint item, an alias, a script manifest).
pub(super) fn uses_commands(pack: &super::Pack) -> bool {
    use super::{PackAliasTarget, PackEndpointItem};
    !pack.commands.is_empty()
        || pack.scripts.values().any(|s| !s.commands.is_empty())
        || pack.endpoints.values().any(|e| {
            e.items
                .iter()
                .any(|i| matches!(i, PackEndpointItem::Command(_)))
                || e.aliases
                    .values()
                    .any(|a| matches!(a, PackAliasTarget::Command(_)))
        })
}

fn default_max_output_bytes() -> u32 {
    65536
}
