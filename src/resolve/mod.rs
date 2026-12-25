//! Rows to a validated [`plan::EndpointPlan`]. The invariant chokepoint.
//!
//! [`build_plan`] loads one endpoint's explicit item list, plans every instance it lists and every
//! instance its scripts' manifests name, plans every endpoint it nests or its scripts call
//! (recursively, roadmap 2d; a cycle fails the plan) (`instance_bind`: I5, the scope rules once more, the
//! authorization's shape, the write ceiling), compiles everything that can be compiled once
//! (path templates, projections, JSON Schemas), folds budgets and computes the reachable-origin
//! set — every statically checkable invariant this crate has (I1's data structure, I2, I3's
//! cross-check, I5, I6's static half), decided here, once, before an executor can exist. Any
//! failure fails the whole plan: a half-valid endpoint must never serve.

pub mod agent;
mod cache;
pub mod command;
mod compile;
mod digest;
pub mod draft;
mod instance_bind;
mod origins;
mod package;
pub mod plan;
mod setup;
mod tools;

pub use cache::PlanCache;
pub use package::{build_package_plan, build_script_plan};
pub use plan::{EndpointPlan, PlanKind};

use crate::model::Scope;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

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

    #[error(
        "endpoint {endpoint:?} lists command {command:?}, which is a write; it needs write_ceiling write"
    )]
    CommandAboveCeiling { endpoint: String, command: String },
}

/// Loads endpoint `slug`'s definitions, validates every static invariant, and returns the
/// resulting immutable plan — or the first violation found, naming what failed.
pub async fn build_plan<C: Conn>(
    stores: &Stores<C>,
    scope: Scope,
    slug: &Slug,
) -> Result<EndpointPlan, ResolveError> {
    build_plan_in(stores, scope, slug, &mut Vec::new()).await
}

type PlanFuture<'a> = Pin<Box<dyn Future<Output = Result<EndpointPlan, ResolveError>> + Send + 'a>>;

/// [`build_plan`] with the stack of endpoints being planned above it, which a cycle runs into.
fn build_plan_in<'a, C: Conn>(
    stores: &'a Stores<C>,
    scope: Scope,
    slug: &'a Slug,
    visiting: &'a mut Vec<Slug>,
) -> PlanFuture<'a> {
    Box::pin(async move {
        if visiting.contains(slug) {
            let mut path: Vec<String> = visiting.iter().map(|s| s.as_str().to_owned()).collect();
            path.push(slug.as_str().to_owned());
            return Err(ResolveError::EndpointCycle { path });
        }
        visiting.push(slug.clone());
        let plan = plan_one(stores, scope, slug, visiting).await;
        visiting.pop();
        plan
    })
}

async fn plan_one<C: Conn>(
    stores: &Stores<C>,
    scope: Scope,
    slug: &Slug,
    visiting: &mut Vec<Slug>,
) -> Result<EndpointPlan, ResolveError> {
    let endpoint = stores
        .endpoint()
        .get(scope, slug)
        .await
        .map_err(|e| ResolveError::Store(e.to_string()))?
        .ok_or_else(|| ResolveError::EndpointNotFound {
            slug: slug.as_str().to_owned(),
        })?;
    plan_def(stores, scope, endpoint, plan::PlanKind::Endpoint, visiting).await
}

/// Plans `endpoint` (a row, or a script's synthetic package — [`package`]).
async fn plan_def<C: Conn>(
    stores: &Stores<C>,
    scope: Scope,
    endpoint: crate::model::EndpointDef,
    kind: plan::PlanKind,
    visiting: &mut Vec<Slug>,
) -> Result<EndpointPlan, ResolveError> {
    let mut instances = BTreeMap::new();
    let mut broken_instances: BTreeSet<Slug> = BTreeSet::new();
    let mut exposed: BTreeSet<Slug> = BTreeSet::new();
    let mut scripts: BTreeMap<Slug, ScriptDef> = BTreeMap::new();
    let mut nested: BTreeMap<Slug, Arc<EndpointPlan>> = BTreeMap::new();
    let mut exposed_nested: BTreeSet<Slug> = BTreeSet::new();
    let mut commands = BTreeMap::new();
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
            EndpointItem::Endpoint(child) => {
                let plan =
                    nested_plan(stores, &endpoint.slug, endpoint.scope, child, visiting).await?;
                nested.insert(child.clone(), Arc::new(plan));
                exposed_nested.insert(child.clone());
            }
            EndpointItem::Command(slug) => {
                // Every command is a write (Rozhodnutí 4/O3).
                if endpoint.write_ceiling != crate::model::Access::Write {
                    return Err(ResolveError::CommandAboveCeiling {
                        endpoint: endpoint.slug.as_str().to_owned(),
                        command: slug.as_str().to_owned(),
                    });
                }
                let planned = command::plan_command(stores, endpoint.scope, slug).await?;
                commands.insert(slug.clone(), planned);
            }
        }
    }

    // Definer rights (design §9): a listed script reaches its manifest's instances even when the
    // endpoint does not expose them as tools — but only within the same write ceiling.
    let mut script_instances = BTreeMap::new();
    let mut script_endpoints = BTreeMap::new();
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
        // `endpoint()` reaches whole endpoints, each under its own ceiling and aliases.
        for target in &script.endpoints {
            if !nested.contains_key(target) {
                let plan =
                    nested_plan(stores, &endpoint.slug, script.scope, target, visiting).await?;
                nested.insert(target.clone(), Arc::new(plan));
            }
        }
        script_endpoints.insert(slug.clone(), script.endpoints.clone());
    }

    let (command_plans, script_commands) = command::script_commands(stores, &scripts).await?;
    let (agent_plans, script_agents) = agent::script_agents(stores, &scripts).await?;

    let origins = origins::reachable_origins(instances.values().flat_map(|i| i.methods.values()))?;
    let tools = tools::build_tools(
        &endpoint,
        &instances,
        &exposed,
        &scripts,
        &nested,
        &exposed_nested,
        &commands,
    )?;
    let digest = digest::compute(
        &endpoint,
        &instances,
        &broken_instances,
        &scripts,
        &tools,
        &nested,
        (&commands, &command_plans),
    );
    let digest = digest::with_agents(digest, &agent_plans);

    let mut plan = EndpointPlan {
        scope,
        slug: endpoint.slug,
        kind,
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
        nested,
        script_endpoints,
        commands,
        command_plans,
        script_commands,
        agents: Default::default(),
        agent_plans,
        script_agents,
    };
    plan.versions = draft::plan_versions(stores, &plan)
        .await
        .map_err(|e| ResolveError::Store(e.to_string()))?;
    Ok(plan)
}

/// The plan of endpoint `child`, referenced from `parent` (an object in `scope`): the scope rules
/// once more (a space endpoint never reaches a personal one), then planned in full.
async fn nested_plan<C: Conn>(
    stores: &Stores<C>,
    parent: &Slug,
    scope: Scope,
    child: &Slug,
    visiting: &mut Vec<Slug>,
) -> Result<EndpointPlan, ResolveError> {
    let not_found = || ResolveError::NestedEndpointNotFound {
        endpoint: parent.as_str().to_owned(),
        nested: child.as_str().to_owned(),
    };
    let child_scope = stores
        .endpoint()
        .scope_of(child)
        .await
        .map_err(|e| ResolveError::Store(e.to_string()))?
        .ok_or_else(not_found)?;
    use crate::authz::scope_rules::{Reference, ScopeRuleError, check};
    match check(Reference::Endpoint("endpoint"), scope, child_scope) {
        Ok(()) => {}
        Err(ScopeRuleError::ForeignScope { .. }) => return Err(not_found()),
        Err(e) => {
            return Err(ResolveError::NestedScope {
                endpoint: parent.as_str().to_owned(),
                message: e.to_string(),
            });
        }
    }
    build_plan_in(stores, child_scope, child, visiting).await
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
