//! [`ResolveError`] — split from `resolve/mod.rs` to keep it under the line cap.

use std::collections::BTreeSet;

use serde::Serialize;
use thiserror::Error;

use crate::http::TemplateError;

/// Everything that can make [`build_plan`] fail, each naming the definition responsible.
/// `Serialize` so this can reach `GET /api/endpoints/{slug}/plan` (a later chunk) verbatim
/// instead of a generic 500.
#[derive(Debug, Clone, PartialEq, Error, Serialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum ResolveError {
    #[error("endpoint {slug:?} does not exist")]
    EndpointNotFound { slug: String },

    /// Any store read failure encountered while assembling a plan. `StoreError` itself isn't
    /// `Clone`/`Serialize` (it deliberately never carries a raw `DbErr`), so this carries its
    /// rendered message instead — the original is already logged at `error` level by
    /// `store::db_err` before it gets here.
    #[error("{0}")]
    Store(String),

    #[error("api_call {api_call:?}'s path template: {source}")]
    Template {
        api_call: String,
        #[source]
        source: TemplateError,
    },

    #[error(
        "api_call {api_call:?}: path template placeholders {placeholders:?} do not match its `location = path` params {path_params:?}"
    )]
    PathParamMismatch {
        api_call: String,
        placeholders: BTreeSet<String>,
        path_params: BTreeSet<String>,
    },

    #[error("api_call {api_call:?} projection field {field:?}: {message}")]
    Projection {
        api_call: String,
        field: String,
        message: String,
    },

    #[error(
        "api_call {api_call:?} on service {service:?}: origin {origin} is not in that service's allowlist"
    )]
    OriginNotAllowed {
        api_call: String,
        service: String,
        origin: String,
    },

    #[error(
        "instance {instance:?} is bound to {bound_origin}, not its service's origin {service_origin}"
    )]
    InstanceOriginMismatch {
        instance: String,
        bound_origin: String,
        service_origin: String,
    },

    #[error("instance {instance:?} does not exist")]
    InstanceNotFound { instance: String },

    #[error("script {script:?} does not exist")]
    ScriptNotFound { script: String },

    #[error("instance {instance:?}: {message}")]
    ScopeRule { instance: String, message: String },

    #[error("alias {alias:?} names a target this endpoint does not expose")]
    UnknownAliasTarget { alias: String },

    #[error("tool name {name:?} is claimed by more than one selected api_call/script")]
    DuplicateToolName { name: String },

    #[error(
        "endpoint_aliases: more than one alias names the same target ({target:?}): {aliases:?}"
    )]
    AmbiguousAlias {
        target: String,
        aliases: Vec<String>,
    },

    #[error("endpoints reference each other in a cycle: {}", path.join(" → "))]
    EndpointCycle { path: Vec<String> },

    #[error("endpoint {endpoint:?} references endpoint {nested:?}, which does not exist")]
    NestedEndpointNotFound { endpoint: String, nested: String },

    #[error("endpoint {endpoint:?}: {message}")]
    NestedScope { endpoint: String, message: String },

    #[error("command {command:?} does not exist")]
    CommandNotFound { command: String },

    #[error("command {command:?}: {message}")]
    Command { command: String, message: String },
    #[error("agent {agent:?} does not exist")]
    AgentNotFound { agent: String },
    #[error("agent {agent:?}: {message}")]
    Agent { agent: String, message: String },

    /// One ceiling rule (issue #52): an item declared above the endpoint's write ceiling.
    #[error(
        "endpoint {endpoint:?} lists {kind} {item:?}, which is declared write; it needs write_ceiling write"
    )]
    AboveCeiling {
        endpoint: String,
        kind: &'static str,
        item: String,
    },

    /// An agent is always a write: a script declared `read` cannot start one (issue #52).
    #[error("script {script:?} is declared read but names agents; an agent is always a write")]
    ReadScriptNamesAgent { script: String },

    /// A script declared `read` runs no command declared `write` (issue #52).
    #[error(
        "script {script:?} is declared read but its commands manifest names {command:?}, which is declared write"
    )]
    ReadScriptNamesWriteCommand { script: String, command: String },
}
