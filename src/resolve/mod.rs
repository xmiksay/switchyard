//! Rows to a validated [`plan::EndpointPlan`]. The invariant chokepoint.
//!
//! [`build_plan`] loads one endpoint's explicit item list, plans every instance it lists and every
//! instance its scripts' manifests name (`instance_bind`: I5, the scope rules once more, the
//! authorization's shape, the write ceiling), compiles everything that can be compiled once
//! (path templates, projections, JSON Schemas), folds budgets and computes the reachable-origin
//! set — every statically checkable invariant this crate has (I1's data structure, I2, I3's
//! cross-check, I5, I6's static half), decided here, once, before an executor can exist. Any
//! failure fails the whole plan: a half-valid endpoint must never serve.

mod cache;
mod compile;
mod digest;
pub mod draft;
mod instance_bind;
mod origins;
pub mod plan;
mod tools;

pub use cache::PlanCache;
pub use plan::EndpointPlan;

use crate::model::Scope;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

use serde::Serialize;
use thiserror::Error;

use crate::http::TemplateError;
use crate::model::{EndpointItem, ScriptDef, Slug};
use crate::store::{Conn, Stores};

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
}

/// Loads endpoint `slug`'s definitions, validates every static invariant, and returns the
/// resulting immutable plan — or the first violation found, naming what failed.
pub async fn build_plan<C: Conn>(
    stores: &Stores<C>,
    scope: Scope,
    slug: &Slug,
) -> Result<EndpointPlan, ResolveError> {
    let endpoint = stores
        .endpoint()
        .get(scope, slug)
        .await
        .map_err(|e| ResolveError::Store(e.to_string()))?
        .ok_or_else(|| ResolveError::EndpointNotFound {
            slug: slug.as_str().to_owned(),
        })?;

    let mut instances = BTreeMap::new();
    let mut broken_instances: BTreeSet<Slug> = BTreeSet::new();
    let mut exposed: BTreeSet<Slug> = BTreeSet::new();
    let mut scripts: BTreeMap<Slug, ScriptDef> = BTreeMap::new();
    for item in &endpoint.items {
        match item {
            EndpointItem::Instance(instance) => {
                let planned = instance_bind::plan_instance(
                    stores,
                    endpoint.scope,
                    "endpoint",
                    instance,
                    endpoint.write_ceiling,
                )
                .await?;
                match planned {
                    Some(planned) => {
                        exposed.insert(instance.clone());
                        instances.insert(instance.clone(), planned);
                    }
                    None => {
                        broken_instances.insert(instance.clone());
                    }
                }
            }
            EndpointItem::Script(script) => {
                let def = load_script(stores, endpoint.scope, script).await?;
                scripts.insert(script.clone(), def);
            }
        }
    }

    // Definer rights (design §9): a listed script reaches its manifest's instances even when the
    // endpoint does not expose them as tools — but only within the same write ceiling.
    let mut script_instances = BTreeMap::new();
    for (slug, script) in &scripts {
        for instance in &script.instances {
            if !instances.contains_key(instance) && !broken_instances.contains(instance) {
                let planned = instance_bind::plan_instance(
                    stores,
                    script.scope,
                    "script",
                    instance,
                    endpoint.write_ceiling,
                )
                .await?;
                match planned {
                    Some(planned) => {
                        instances.insert(instance.clone(), planned);
                    }
                    None => {
                        broken_instances.insert(instance.clone());
                    }
                }
            }
        }
        script_instances.insert(slug.clone(), script.instances.clone());
    }

    let origins = origins::reachable_origins(instances.values().flat_map(|i| i.methods.values()))?;
    let tools = tools::build_tools(
        &endpoint.aliases,
        &endpoint.budgets,
        &instances,
        &exposed,
        &scripts,
    )?;
    let digest = digest::compute(
        &endpoint.slug,
        endpoint.write_ceiling,
        endpoint.budgets,
        &instances,
        &broken_instances,
        &scripts,
        &tools,
    );

    let mut plan = EndpointPlan {
        scope,
        slug: endpoint.slug,
        write_ceiling: endpoint.write_ceiling,
        instructions: endpoint.instructions,
        tools,
        instances,
        broken_instances,
        scripts,
        script_instances,
        origins,
        budgets: endpoint.budgets,
        digest,
        versions: BTreeMap::new(),
        draft: None,
        nested: BTreeMap::new(),
        script_endpoints: BTreeMap::new(),
    };
    plan.versions = draft::plan_versions(stores, &plan)
        .await
        .map_err(|e| ResolveError::Store(e.to_string()))?;
    Ok(plan)
}

async fn load_script<C: Conn>(
    stores: &Stores<C>,
    scope: Scope,
    slug: &Slug,
) -> Result<ScriptDef, ResolveError> {
    let not_found = || ResolveError::ScriptNotFound {
        script: slug.as_str().to_owned(),
    };
    let script = stores
        .script()
        .get(scope, slug)
        .await
        .map_err(|e| ResolveError::Store(e.to_string()))?
        .ok_or_else(not_found)?
        .script;
    Ok(script)
}
