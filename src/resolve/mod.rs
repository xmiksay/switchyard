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
mod error;
mod instance_bind;
mod origins;
mod package;
pub mod plan;
mod setup;
pub(crate) mod slice;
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

use crate::model::{Access, EndpointDef, EndpointItem, ScriptDef, Slug};
use crate::store::{Conn, Stores};

pub use error::ResolveError;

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
    endpoint: EndpointDef,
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
    let mut prompts = BTreeMap::new();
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
                check_ceiling(&endpoint, "script", script, def.access)?;
                scripts.insert(script.clone(), def);
            }
            EndpointItem::Endpoint(child) => {
                let plan =
                    nested_plan(stores, &endpoint.slug, endpoint.scope, child, visiting).await?;
                nested.insert(child.clone(), Arc::new(plan));
                exposed_nested.insert(child.clone());
            }
            EndpointItem::Command(slug) => {
                let planned = command::plan_command(stores, endpoint.scope, slug).await?;
                check_ceiling(&endpoint, "command", slug, planned.def.access)?;
                commands.insert(slug.clone(), planned);
            }
            EndpointItem::Skill(slug) => {
                let skill = stores
                    .skill()
                    .get(endpoint.scope, slug)
                    .await
                    .map_err(|e| ResolveError::Store(e.to_string()))?
                    .ok_or_else(|| ResolveError::Agent {
                        agent: endpoint.slug.as_str().to_owned(),
                        message: format!("skill {:?} does not exist", slug.as_str()),
                    })?;
                prompts.insert(slug.clone(), skill.spec);
            }
        }
    }

    // Definer rights (design §9): a listed script reaches its manifest's instances even when the
    // endpoint does not expose them as tools — but only within the same write ceiling.
    let mut script_instances = BTreeMap::new();
    let mut script_endpoints = BTreeMap::new();
    for (slug, script) in &scripts {
        if script.access == Access::Read && !script.agents.is_empty() {
            return Err(ResolveError::ReadScriptNamesAgent {
                script: slug.as_str().to_owned(),
            });
        }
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
    let digest = digest::with_prompts(digest, &prompts);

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
        prompts,
    };
    plan.versions = draft::plan_versions(stores, &plan)
        .await
        .map_err(|e| ResolveError::Store(e.to_string()))?;
    Ok(plan)
}

/// One ceiling rule (issue #52): a script or command `endpoint` lists must be declared at or
/// below its write ceiling — the item is refused, not silently dropped like a method above it,
/// because the endpoint names it explicitly.
fn check_ceiling(
    endpoint: &EndpointDef,
    kind: &'static str,
    item: &Slug,
    access: Access,
) -> Result<(), ResolveError> {
    if access > endpoint.write_ceiling {
        return Err(ResolveError::AboveCeiling {
            endpoint: endpoint.slug.as_str().to_owned(),
            kind,
            item: item.as_str().to_owned(),
        });
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(ceiling: Access) -> EndpointDef {
        EndpointDef {
            scope: Scope::Space,
            slug: "ep".parse().unwrap(),
            items: vec![],
            write_ceiling: ceiling,
            budgets: Default::default(),
            instructions: None,
            enabled: true,
            aliases: BTreeMap::new(),
        }
    }

    /// Issue #52: one ceiling rule over every declarable kind — ceiling × access × kind.
    #[test]
    fn an_item_declared_above_the_ceiling_is_refused() {
        let item: Slug = "x".parse().unwrap();
        for kind in ["script", "command"] {
            for (ceiling, access, allowed) in [
                (Access::Read, Access::Read, true),
                (Access::Read, Access::Write, false),
                (Access::Write, Access::Read, true),
                (Access::Write, Access::Write, true),
            ] {
                let result = check_ceiling(&endpoint(ceiling), kind, &item, access);
                assert_eq!(
                    result.is_ok(),
                    allowed,
                    "{kind} {access:?} under {ceiling:?}"
                );
                if let Err(e) = result {
                    assert_eq!(
                        e,
                        ResolveError::AboveCeiling {
                            endpoint: "ep".to_owned(),
                            kind,
                            item: "x".to_owned(),
                        }
                    );
                }
            }
        }
    }
}
