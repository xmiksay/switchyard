//! An endpoint is an MCP surface: an explicit list of items (whole instances and scripts), plus a
//! write ceiling and a folded budget (roadmap 2b). `resolve::build_plan` turns the list into tools
//! and enforces `write_ceiling` — this type only holds the row shape.

use std::collections::BTreeMap;

use super::Scope;
use super::api_call::Access;
use super::budget::Budgets;
use super::slug::Slug;

/// One `endpoint_items` row. An instance contributes every method of its service (those above
/// the write ceiling are filtered out); a script contributes itself; a nested endpoint every tool
/// it has (its own ceiling and aliases applied, roadmap 2d) that is not declared above this
/// endpoint's ceiling too (issue #52).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum EndpointItem {
    Instance(Slug),
    Script(Slug),
    Endpoint(Slug),
    /// A command (Fáze 4): itself, as one tool — never under a `read` write ceiling.
    Command(Slug),
    /// A skill (Fáze 7): no tool, an MCP prompt.
    Skill(Slug),
}

/// What an alias renames: one method of an instance, a script, or one tool of a nested endpoint
/// (by its name on that endpoint).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum AliasTarget {
    Method { instance: Slug, method: Slug },
    Script(Slug),
    EndpointTool { endpoint: Slug, tool: String },
    Command(Slug),
}

#[derive(Debug, Clone, PartialEq)]
pub struct EndpointDef {
    /// See `model::Service::scope`. Every item and alias target is in this same scope (enforced
    /// at write time, `store::endpoint`, and again in `resolve`).
    pub scope: Scope,
    pub slug: Slug,
    pub items: Vec<EndpointItem>,
    /// The highest `Access` a method this endpoint exposes may declare; methods above it are not
    /// tools, and a script under this endpoint cannot call them either.
    pub write_ceiling: Access,
    pub budgets: Budgets,
    pub instructions: Option<String>,
    pub enabled: bool,
    /// alias -> target, from `endpoint_aliases`.
    pub aliases: BTreeMap<String, AliasTarget>,
}
