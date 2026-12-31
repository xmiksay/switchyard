//! Agents (roadmap Fáze 7): a oneshot Claude Code run on a runner with a prepared workspace
//! (setup checkouts, skills, subagents), switchyard endpoints over MCP with a run token, and a
//! structured result validated against its `output_schema`. [`runtime`] is the daemon's half
//! (the [`runtime::AgentRuntime`] seam and its one implementation, Claude Code); the rest is the
//! server's pure half.

pub mod chat;
pub mod check;
pub mod config;
pub mod memory;
pub mod prompt;
pub mod runtime;
pub mod spec;

pub use spec::{AgentDef, AgentSpec, SkillDef, SkillSpec, SubagentSpec};
