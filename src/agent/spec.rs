//! An agent's and a skill's definition (roadmap Fáze 7) — one serde shape for the pack, the API,
//! the versioned content and the `spec` column, so what a human approves is byte for byte what
//! runs. An agent is a package like a command: params (input schema), a mandatory
//! `output_schema`, setup steps, runner labels and limits — plus the CLI's model, prompts,
//! tools, the endpoints it reaches over MCP, its skills and subagents. No account: the runner's
//! operator logs the CLI in (Rozhodnutí 7/Q2).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::memory::MemoryLimits;
use crate::model::{CommandParam, Scope, SetupStep, Slug};
use crate::pack::{PackCommandParam, PackRunner};

/// A skill: `SKILL.md` (front matter `name`/`description`, then `body`) and its files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillSpec {
    pub description: String,
    pub body: String,
    /// Relative path → text, beside `SKILL.md`.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "crate::model::string_map::files"
    )]
    pub files: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubagentSpec {
    pub description: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
}

fn claude_code() -> String {
    "claude_code".into()
}

fn oneshot() -> String {
    "oneshot".into()
}

fn default_permission_mode() -> String {
    "default".into()
}

fn default_max_output_bytes() -> u32 {
    1024 * 1024
}

/// No `deny_unknown_fields`: the API flattens this beside `slug` and `scope`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default = "claude_code")]
    pub runtime: String,
    /// `oneshot` (Fáze 7) or `session` (Fáze 8: interactive, multi-turn).
    #[serde(default = "oneshot")]
    pub mode: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// `--max-budget-usd` of one run.
    pub max_budget_usd: f64,
    /// Spend of all runs since midnight UTC (plus what running ones may still spend).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_budget_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrent: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    /// The prompt, `{{param}}` replaced by the run's values.
    #[serde(default)]
    pub prompt_template: String,
    #[serde(default)]
    pub params: Vec<PackCommandParam>,
    /// JSON Schema of the structured result (mandatory for a oneshot, Rozhodnutí 7/Q5, R7/Q7).
    /// A session's result is fixed (`{last_text, turns, ended_by, cost_usd}`, Rozhodnutí 8/Q2):
    /// it has none (`null` or `{}`).
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub output_schema: Value,
    /// Switchyard endpoints the agent reaches over MCP with its run token.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub endpoints: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub skills: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub subagents: BTreeMap<String, SubagentSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disallowed_tools: Vec<String>,
    #[serde(default = "default_permission_mode")]
    pub permission_mode: String,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        with = "serde_norway::with::singleton_map_recursive"
    )]
    pub setup: Vec<SetupStep>,
    /// Scope variables (Fáze 12) the agent's process receives, by name — of its own scope.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub vars: BTreeSet<String>,
    pub runner: PackRunner,
    pub max_duration_ms: u64,
    pub queue_ttl_ms: u64,
    #[serde(default = "default_max_output_bytes")]
    pub max_output_bytes: u32,
    /// A session (Fáze 8): after a turn's end with no new message for this long its process ends
    /// (required for a session, refused for a oneshot).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_timeout_ms: Option<u64>,
    /// A session: how long the runner keeps its workspace after a run ends — the window a
    /// message continues it in (default 24 h, refused for a oneshot).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_ttl_ms: Option<u64>,
    /// Memory limits (issue #65); absent: the defaults, so an older version's hash holds.
    /// `max_files: 0` turns memory off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<MemoryLimits>,
}

/// A session's workspace lifetime when the agent sets none.
pub const DEFAULT_WORKSPACE_TTL_MS: u64 = 24 * 3600 * 1000;
/// The longest a session's workspace is kept.
pub const MAX_WORKSPACE_TTL_MS: u64 = 7 * 24 * 3600 * 1000;

impl AgentSpec {
    pub fn is_session(&self) -> bool {
        self.mode == "session"
    }

    pub fn workspace_ttl_ms(&self) -> u64 {
        self.workspace_ttl_ms.unwrap_or(DEFAULT_WORKSPACE_TTL_MS)
    }

    /// The memory limits in force (issue #65).
    pub fn memory_limits(&self) -> MemoryLimits {
        self.memory.unwrap_or_default()
    }

    pub fn max_duration(&self) -> Duration {
        Duration::from_millis(self.max_duration_ms)
    }

    pub fn queue_ttl(&self) -> Duration {
        Duration::from_millis(self.queue_ttl_ms)
    }

    /// The typed params (`vars`), or a message when one does not convert.
    pub fn params(&self) -> Result<Vec<CommandParam>, String> {
        crate::pack::convert::command_params_from_pack(&self.params).map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentDef {
    pub scope: Scope,
    pub slug: Slug,
    pub spec: AgentSpec,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDef {
    pub scope: Scope,
    pub slug: Slug,
    pub spec: SkillSpec,
}
