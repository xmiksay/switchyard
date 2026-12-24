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
//! **Version 2** (2b): endpoints are an explicit list of `items` (`{instance: x}` / `{script: y}`),
//! scripts carry their `instances` manifest, and an alias names `{method: {instance, method}}` or
//! `{script: y}`.

pub(crate) mod convert;
pub mod export;
pub mod import;
mod import_space;
pub mod snapshot;
pub mod validate;
pub(crate) mod validate_credentials;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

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
    #[serde(default)]
    pub endpoints: BTreeMap<String, PackEndpoint>,
    /// The full tag vocabulary used by [`Self::api_calls`] and [`Self::scripts`] in this pack —
    /// informational (a human skimming the YAML sees the vocabulary in one place without
    /// hunting through every item) and checked by [`validate`] to actually equal that union, so
    /// it can never silently drift from what the items themselves declare.
    #[serde(default)]
    pub tags: BTreeSet<String>,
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
    #[serde(default)]
    pub tags: BTreeSet<String>,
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
    /// Pack-format-1 keys, accepted only to be refused by [`validate`].
    #[serde(default, flatten, skip_serializing)]
    pub v1: V1ScriptKeys,
    #[serde(default)]
    pub budgets: PackBudgets,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub tags: BTreeSet<String>,
}

/// One endpoint item: `{instance: x}` or `{script: y}`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackEndpointItem {
    Instance(String),
    Script(String),
}

/// What an alias renames: `{method: {instance, method}}` or `{script: y}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackAliasTarget {
    Method { instance: String, method: String },
    Script(String),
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

fn default_script_kind() -> String {
    SCRIPT_KIND_RUNE.to_owned()
}

fn default_true() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_pack() -> Pack {
        Pack {
            version: PACK_VERSION,
            services: BTreeMap::from([(
                "svc".to_owned(),
                PackService {
                    base_url: "https://svc.example.com/".to_owned(),
                    origin_allowlist: BTreeSet::from(["https://svc.example.com".to_owned()]),
                    default_headers: BTreeMap::new(),
                    timeout_ms: 5_000,
                    max_concurrency: 4,
                    rate_limit_per_min: None,
                    max_response_bytes: 1_000_000,
                },
            )]),
            api_calls: BTreeMap::new(),
            instances: BTreeMap::new(),
            scripts: BTreeMap::new(),
            endpoints: BTreeMap::new(),
            tags: BTreeSet::new(),
        }
    }

    #[test]
    fn yaml_round_trip_is_lossless() {
        let pack = minimal_pack();
        let yaml = serde_norway::to_string(&pack).expect("serializes");
        let back: Pack = serde_norway::from_str(&yaml).expect("deserializes");
        assert_eq!(pack, back);
    }

    #[test]
    fn missing_optional_fields_default_sensibly() {
        let yaml = "version: 2\nservices: {}\n";
        let pack: Pack = serde_norway::from_str(yaml).expect("deserializes");
        assert_eq!(pack.version, 2);
        assert!(pack.api_calls.is_empty());
        assert!(pack.tags.is_empty());
    }

    /// The specific regression Change 2 exists to prevent: an older pack's top-level
    /// `auth_providers:` key must fail to parse, not silently vanish into a half-imported pack.
    #[test]
    fn a_top_level_auth_providers_key_is_rejected_outright() {
        let yaml = "version: 1\nservices: {}\nauth_providers: {}\n";
        let err = serde_norway::from_str::<Pack>(yaml).unwrap_err();
        assert!(err.to_string().contains("auth_providers"));
    }

    /// A v1 pack's script `callable` and endpoint `tag_expr` are refused, not ignored.
    #[test]
    fn v1_callable_and_tag_expr_are_rejected() {
        let yaml = "version: 2\nscripts:\n  s:\n    source: \"1\"\n    callable: {a: b}\nendpoints:\n  e:\n    tag_expr: has(x)\n";
        let pack: Pack = serde_norway::from_str(yaml).expect("parses");
        let errors = validate(&pack).unwrap_err();
        let text = format!("{errors:?}");
        assert!(
            text.contains("callable") && text.contains("tag_expr"),
            "{text}"
        );
    }

    #[test]
    fn items_and_aliases_have_the_documented_yaml_shape() {
        let yaml = "items:\n- instance: crm\n- script: s\naliases:\n  list: {method: {instance: crm, method: list-things}}\n";
        let e: PackEndpoint = serde_norway::from_str(yaml).expect("parses");
        assert_eq!(
            e.items,
            vec![
                PackEndpointItem::Instance("crm".into()),
                PackEndpointItem::Script("s".into())
            ]
        );
        assert_eq!(
            e.aliases["list"],
            PackAliasTarget::Method {
                instance: "crm".into(),
                method: "list-things".into()
            }
        );
    }
}
