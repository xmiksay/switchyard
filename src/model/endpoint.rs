//! An endpoint is an MCP surface: a tag expression selecting which api_calls/scripts are exposed
//! as tools, plus a write ceiling and a folded budget. `resolve::build_plan` is what actually
//! evaluates `tag_expr` against every candidate's tags and enforces `write_ceiling` — this type
//! only holds the compiled-from-row shape.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use super::Scope;
use super::api_call::Access;
use super::budget::Budgets;
use super::slug::Slug;
use super::tag::TagExpr;

/// One `endpoint_aliases` row: an alternate tool name for an api_call or script selected by
/// `tag_expr`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndpointTarget {
    ApiCall(Slug),
    Script(Slug),
}

#[derive(Debug, Clone, PartialEq)]
pub struct EndpointDef {
    /// See `model::Service::scope`. Every alias target and every entry in `auth_providers`
    /// is in this same scope (enforced at write time, `store::endpoint`).
    pub scope: Scope,
    pub slug: Slug,
    pub tag_expr: TagExpr,
    /// The highest `Access` any api_call/script selected by this endpoint may declare.
    pub write_ceiling: Access,
    pub budgets: Budgets,
    pub instructions: Option<String>,
    pub enabled: bool,
    /// alias -> target, from `endpoint_aliases`.
    pub aliases: BTreeMap<String, EndpointTarget>,
    /// `endpoint_auth_providers`: which auth providers this endpoint may bind to. Empty means
    /// every provider belonging to a selected api_call's service; a service has at most one
    /// (see `model::AuthProvider`), so this restricts by service, not by api_call — an api_call
    /// declares no auth provider of its own. See `resolve::auth_bind`.
    pub auth_providers: BTreeSet<Slug>,
}
