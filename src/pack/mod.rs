//! YAML packs: the portable, credential-free export/import format for a curated set of
//! services, api_calls, scripts and endpoints — the seed for `plan.md` §6 ("Sdílení"). Postgres
//! is this crate's source of truth (see `lib.rs`'s module doc); a pack is what a human moves
//! between instances, or checks into git as `examples/demo.pack.yaml`.
//!
//! Three properties are non-negotiable (`plan.md` §6 restated in the C13 brief):
//! - **A pack never contains a credential, nor a reference to one.** There is no field anywhere
//!   in this module a secret *value*, or even an authorization *reference*, could occupy — a
//!   pack carries no authorization at all (see this module's own note below).
//!   [`validate_credentials`] is the backstop for the one way that guarantee could still be
//!   defeated: a human pasting a live token into a free-text field that wasn't meant to hold one.
//! - **A pack never contains database ids or timestamps.** Every reference here is a slug
//!   (`String` on the wire, validated into [`crate::model::Slug`] by [`convert`]), so importing
//!   the same pack into a different instance reproduces the identical
//!   [`crate::resolve::EndpointPlan`] digest — that round trip is `tests/pack_roundtrip.rs`'s
//!   highest-value assertion.
//! - **A pack contains no executable code beyond pure transformations.** A projection is a
//!   declarative JSONPath string. A script's Rune source is the one deliberate exception, and is
//!   exactly why plan.md's import review treats tool descriptions (and, by extension, a script's
//!   source) as untrusted content before it reaches a human's screen.
//!
//! This module only defines the document shape and its conversions to/from [`crate::model`]
//! types ([`convert`], private — [`export`]/[`import`]/[`validate`] are its only callers).
//! [`export::export_endpoint`] walks a live database into a [`Pack`]; [`validate::validate`]
//! checks a `Pack` value in isolation, before any transaction opens; [`import::import`] upserts
//! a validated `Pack` into the database.
//!
//! **A pack carries no authorization at all** (identity §7, roadmap 2b): `instances` name only
//! their service (and optionally the human-set `bound_origin`); import creates them with the
//! `none` authorization, and wiring a credential up is a signed-in human's job in the UI (I5).
//! There is no `authorizations` or `external_apps` map, and `#[serde(deny_unknown_fields)]` turns
//! a v1 pack's `auth_providers:`, `callable:` or `tag_expr:` into a parse error rather than a
//! silently half-imported pack.
//!
//! **Version 2** (2b): endpoints are an explicit list of `items` (`{instance: x}` / `{script: y}`
//! / `{endpoint: z}` since 2d), scripts carry their `instances` (and, since 2d, `endpoints`)
//! manifest, and an alias names `{method: {instance, method}}`, `{script: y}` or
//! `{endpoint_tool: {endpoint, tool}}`.
//!
//! **No tags** (issue #53): tags are orientation only, outside every definition. An older
//! pack's `tags` (the top-level vocabulary, an api_call's or a script's own) is accepted and
//! ignored; export never writes one.

mod command;
pub(crate) mod convert;
pub mod export;
pub mod import;
mod import_checks;
mod import_space;
pub mod snapshot;
pub mod validate;
pub(crate) mod validate_credentials;
mod validate_subject;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use command::{PackCommand, PackCommandParam, PackRunner};
pub use convert::ConvertError;
pub use export::{ExportError, export_endpoint};
pub use import::{ImportChange, ImportError, ImportReport, import};
pub use validate::{ValidationError, validate};

/// The only format version this crate writes or accepts. Bumped only on a breaking shape
/// change; a mismatch is a [`ValidationError`], not a raw serde failure, so the error names the
/// pack's own declared version instead of an opaque "missing field" message.
pub const PACK_VERSION: u32 = 2;

/// The document. Every collection is a `BTreeMap`/`BTreeSet` — never `Hash*` — so re-exporting
/// the same definitions always produces byte-identical YAML (I7's "no `Hash*`" rule, extended to
/// this crate's one on-disk format: a diff between two exports of an unchanged definition set
/// must be empty).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pack {
    pub version: u32,
    #[serde(default)]
    pub services: BTreeMap<String, PackService>,
    #[serde(default)]
    pub api_calls: BTreeMap<String, PackApiCall>,
    /// Instances without an authorization (`none` on import).
    #[serde(default)]
    pub instances: BTreeMap<String, PackInstance>,
    #[serde(default)]
    pub scripts: BTreeMap<String, PackScript>,
    /// Commands (Fáze 4): space only.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub commands: BTreeMap<String, PackCommand>,
    #[serde(default)]
    pub endpoints: BTreeMap<String, PackEndpoint>,
    /// Skills (Fáze 7): `SKILL.md` + files, shared by agents and offered as MCP prompts.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub skills: BTreeMap<String, crate::agent::SkillSpec>,
    /// Agents (Fáze 7): oneshot Claude Code packages.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub agents: BTreeMap<String, crate::agent::AgentSpec>,
    /// A pack carries no tags (issue #53: tags are orientation, outside every definition); an
    /// older pack's tag vocabulary is accepted and ignored, never written.
    #[serde(default, rename = "tags", skip_serializing)]
    pub legacy_tags: Option<serde::de::IgnoredAny>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackService {
    pub base_url: String,
    #[serde(default)]
    pub origin_allowlist: BTreeSet<String>,
    #[serde(default)]
    pub default_headers: BTreeMap<String, String>,
    pub timeout_ms: u32,
    pub max_concurrency: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_per_min: Option<u32>,
    pub max_response_bytes: u64,
}

/// An instance in a pack: a service and, optionally, its human-set origin. Never an
/// authorization.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackInstance {
    pub service: String,
    /// Defaults to the service's own origin on import.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bound_origin: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackParamLocation {
    Path,
    Query,
    Header,
    /// The JSON pointer (as a plain string; see [`convert`] for the parse) the value is spliced
    /// into the request body at.
    Body(String),
    /// Never binds into an HTTP request — a script's own input. See
    /// [`crate::model::ParamLocation::Local`].
    Local,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackParam {
    pub name: String,
    pub location: PackParamLocation,
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    /// Set by the definer; a caller can never supply or see this. `validate` rejects
    /// `required: true` alongside a `fixed` value — a fixed param cannot also be required,
    /// mirroring the DB's own `CHECK(fixed_value IS NULL OR required = false)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enum_values: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub position: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackCardinality {
    One,
    Many,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackProjectionField {
    pub name: String,
    pub path: String,
    pub cardinality: PackCardinality,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coerce: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PackProjection {
    #[serde(default)]
    pub fields: Vec<PackProjectionField>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PackPagination {
    #[default]
    None,
    Cursor {
        next_cursor_path: String,
        query_param: String,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackBudgets {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_calls: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wall_clock_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_pages: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrency: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackApiCall {
    /// Which service this call is a method of.
    pub service: String,
    /// An HTTP method token (e.g. `"GET"`), parsed by [`convert`].
    pub method: String,
    pub path_template: String,
    #[serde(default)]
    pub query_fixed: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_template: Option<Value>,
    /// `"read"` or `"write"`.
    pub access: String,
    #[serde(default)]
    pub idempotent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection: Option<PackProjection>,
    #[serde(default)]
    pub pagination: PackPagination,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_response_bytes: Option<u64>,
    #[serde(default)]
    pub params: Vec<PackParam>,
    /// What a model reads to decide whether and when to call this tool. See this module's
    /// doc and `server::mcp::registry::describe` for why this is worth more than the
    /// method/path fallback synthesized when it's absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackScript {
    /// The package kind (roadmap 2c): only `rune` today. Declarative rules later are a new value,
    /// not a new shape.
    #[serde(default = "default_script_kind")]
    pub kind: String,
    pub source: String,
    #[serde(default)]
    pub params: Vec<PackParam>,
    /// The manifest: instances the script's `api(instance, method, ..)` may name.
    #[serde(default)]
    pub instances: BTreeSet<String>,
    /// The endpoints its `endpoint(name, tool, ..)` may name (roadmap 2d).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub endpoints: BTreeSet<String>,
    /// The commands its `command(slug, args)` may run (Fáze 4).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub commands: BTreeSet<String>,
    /// The agents its `agent(name, ..)` may start (Fáze 7).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub agents: BTreeSet<String>,
    /// Pack-format-1 keys, accepted only to be refused by [`validate`].
    #[serde(default, flatten, skip_serializing)]
    pub v1: V1ScriptKeys,
    #[serde(default)]
    pub budgets: PackBudgets,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The JSON Schema its value must conform to — mandatory (Fáze 11; `{}` accepts anything).
    pub output_schema: serde_json::Value,
    /// Its declared access, `"read"` or `"write"` (issue #52) — see [`default_access`].
    #[serde(default = "default_access", skip_serializing_if = "is_write_access")]
    pub access: String,
}

/// One endpoint item: `{instance: x}`, `{script: y}` or `{endpoint: z}` (nested, roadmap 2d).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackEndpointItem {
    Instance(String),
    Script(String),
    Endpoint(String),
    Command(String),
    /// A skill (Fáze 7): offered as an MCP prompt, not a tool.
    Skill(String),
}

/// What an alias renames: `{method: {instance, method}}`, `{script: y}` or
/// `{endpoint_tool: {endpoint, tool}}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackAliasTarget {
    Method { instance: String, method: String },
    Script(String),
    EndpointTool { endpoint: String, tool: String },
    Command(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackEndpoint {
    // YAML would otherwise spell an enum as a `!tag`; the singleton-map form (`- instance: x`)
    // is what a human writes, and it is exactly JSON's externally tagged form.
    #[serde(default, with = "serde_norway::with::singleton_map_recursive")]
    pub items: Vec<PackEndpointItem>,
    #[serde(default = "default_write_ceiling")]
    pub write_ceiling: String,
    #[serde(default)]
    pub budgets: PackBudgets,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// alias -> target: renames a tool's exposed name away from its own slug.
    #[serde(default, with = "serde_norway::with::singleton_map_recursive")]
    pub aliases: BTreeMap<String, PackAliasTarget>,
    /// Pack-format-1 keys, accepted only to be refused by [`validate`].
    #[serde(default, flatten, skip_serializing)]
    pub v1: V1EndpointKeys,
}

/// A script's format-1 keys. `deny_unknown_fields` cannot be combined with the API DTOs'
/// `#[serde(flatten)]`, so the old keys are caught by name and refused by [`validate`] rather
/// than silently ignored (a script whose `callable` vanished would quietly reach nothing).
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
pub struct V1ScriptKeys {
    #[serde(default)]
    pub callable: Option<serde::de::IgnoredAny>,
}

/// An endpoint's format-1 keys (see [`V1ScriptKeys`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
pub struct V1EndpointKeys {
    #[serde(default)]
    pub tag_expr: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    pub auth_providers: Option<serde::de::IgnoredAny>,
}

fn default_write_ceiling() -> String {
    "read".to_owned()
}

/// The only package kind today.
pub const SCRIPT_KIND_RUNE: &str = "rune";

/// A script's or command's declared access when a pack names none: `write` (issue #52). `write`
/// is never written back, so a definition from before the field keeps its version hash.
pub(crate) fn default_access() -> String {
    "write".to_owned()
}

pub(crate) fn is_write_access(access: &str) -> bool {
    access == "write"
}

fn default_script_kind() -> String {
    SCRIPT_KIND_RUNE.to_owned()
}

fn default_true() -> bool {
    true
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
