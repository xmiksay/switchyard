//! A Rune script exposed as a tool. `instances` is I1's declarative half (the `script_instances`
//! manifest): the instances a script may name in `api(instance, method, args)`.
//! `runtime::dispatch` resolves through exactly this set and the instance's planned methods — a
//! name outside it can never reach HTTP.

use std::collections::BTreeSet;

use super::Scope;
use super::api_call::Access;
use super::budget::Budgets;
use super::param::Param;
use super::slug::Slug;

#[derive(Debug, Clone, PartialEq)]
pub struct ScriptDef {
    /// See `model::Service::scope`. Every manifest instance is in this same scope.
    pub scope: Scope,
    pub slug: Slug,
    /// Rune source text; compiling it happens in `script::engine`, not here.
    pub source: String,
    pub params: Vec<Param>,
    /// The manifest: instances the script's `api()`/`api_many()`/`api_try()` may name.
    pub instances: BTreeSet<Slug>,
    /// The endpoints its `endpoint()` may name (roadmap 2d): the space ones from a personal
    /// script too, checked on its owner's `call` each time.
    pub endpoints: BTreeSet<Slug>,
    /// The commands its `command()` may run (Fáze 4): space commands, from a space script only.
    pub commands: BTreeSet<Slug>,
    /// The agents its `agent()` may start (Fáze 7): of its own scope.
    pub agents: BTreeSet<Slug>,
    /// A script's own budget opinion. Never used standalone — always folded with its endpoint's
    /// via `Budgets::fold` (I6), so it can only narrow, never widen, what the endpoint allows.
    pub budgets: Budgets,
    pub description: Option<String>,
    /// The JSON Schema its value must conform to at the end of a run — mandatory since Fáze 11
    /// (`{}` accepts any value). Checked by `schema::output::check` on every write.
    pub output_schema: serde_json::Value,
    /// Its declared access (issue #52), vouched for by the approver who reads the Rune: a `Read`
    /// script dispatches nothing above `Read` and names no agent.
    pub access: Access,
}
