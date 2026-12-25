//! Commands on a plan (roadmap Fáze 4). A command an endpoint lists is a tool of that plan; a
//! command a script's `commands` manifest names is planned as a package of its own
//! ([`command_package`]) that `command()` runs as a child run. Either way it is checked here once
//! more (the static rules of `command::check_def`) and every `env_from` instance is planned: it
//! must exist in the command's scope, have a service, and authorize as an application (`token` or
//! `app`) — a `delegated` or `none` instance has no credential a process could be given.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::model::{Access, CommandDef, Scope, ScriptDef, Slug};
use crate::store::{Conn, Stores};

use super::ResolveError;
use super::plan::{EndpointPlan, PlanKind, PlannedAuth, PlannedInstance, PlannedTool, ToolTarget};

/// A command ready to run: its definition and every `env_from` instance, planned.
#[derive(Debug, Clone)]
pub struct PlannedCommand {
    pub def: CommandDef,
    /// Variable -> the instance whose raw credential fills it.
    pub env_from: BTreeMap<String, PlannedInstance>,
    /// Instance slug -> the instances its setup steps use (Fáze 7).
    pub setup: BTreeMap<String, PlannedInstance>,
}

fn invalid(command: &Slug, message: impl Into<String>) -> ResolveError {
    ResolveError::Command {
        command: command.as_str().to_owned(),
        message: message.into(),
    }
}

/// Loads and plans command `slug`, referenced from an object in `scope`.
pub(super) async fn plan_command<C: Conn>(
    stores: &Stores<C>,
    scope: Scope,
    slug: &Slug,
) -> Result<PlannedCommand, ResolveError> {
    let not_found = || ResolveError::CommandNotFound {
        command: slug.as_str().to_owned(),
    };
    let store = stores.command();
    let found = store
        .scope_of(slug)
        .await
        .map_err(|e| ResolveError::Store(e.to_string()))?;
    // Commands live in the space only; another scope's reference to one reads as not found.
    if found != Some(scope) {
        return Err(not_found());
    }
    let def = store
        .get(scope, slug)
        .await
        .map_err(|e| ResolveError::Store(e.to_string()))?
        .ok_or_else(not_found)?;
    if let Some(problem) = crate::command::check_def(&def).into_iter().next() {
        return Err(invalid(slug, problem));
    }
    let mut env_from = BTreeMap::new();
    for (var, instance) in &def.env_from {
        let planned =
            super::instance_bind::plan_instance(stores, scope, "command", instance, Access::Read)
                .await?
                .ok_or_else(|| {
                    invalid(
                        slug,
                        format!("env_from {var}: instance {:?} is broken", instance.as_str()),
                    )
                })?;
        if !matches!(
            planned.auth,
            PlannedAuth::Token { .. } | PlannedAuth::App { .. }
        ) {
            return Err(invalid(
                slug,
                format!(
                    "env_from {var}: instance {:?} must use a `token` or `app` authorization \
                     (a `{}` one has no credential a process could receive)",
                    instance.as_str(),
                    planned.auth.label()
                ),
            ));
        }
        env_from.insert(var.clone(), planned);
    }
    let setup =
        super::setup::plan_setup(stores, scope, "command", &def.setup, |m| invalid(slug, m))
            .await?;
    Ok(PlannedCommand {
        def,
        env_from,
        setup,
    })
}

/// The tool a planned command is on a plan.
pub(super) fn tool_of(
    name: String,
    command: &PlannedCommand,
    budgets: crate::model::Budgets,
) -> PlannedTool {
    PlannedTool {
        name,
        input_schema: crate::command::input_schema(&command.def),
        target: ToolTarget::Command(command.def.slug.clone()),
        budgets,
        gate: Default::default(),
    }
}

/// Command `slug` of `scope` as a package of its own (`PlanKind::Command`): its only tool, no
/// write ceiling (an approved command is definer rights). What a script's `command()` and a
/// test run of the command run on.
pub(super) async fn command_package<C: Conn>(
    stores: &Stores<C>,
    scope: Scope,
    slug: &Slug,
) -> Result<EndpointPlan, ResolveError> {
    let planned = plan_command(stores, scope, slug).await?;
    let tools = vec![tool_of(
        slug.as_str().to_owned(),
        &planned,
        Default::default(),
    )];
    let commands = BTreeMap::from([(slug.clone(), planned)]);
    let digest = super::digest::compute_package(&commands);
    let mut plan = EndpointPlan {
        scope,
        slug: slug.clone(),
        kind: PlanKind::Command,
        write_ceiling: Access::Write,
        instructions: None,
        tools,
        instances: BTreeMap::new(),
        broken_instances: BTreeSet::new(),
        scripts: BTreeMap::new(),
        script_instances: BTreeMap::new(),
        origins: BTreeSet::new(),
        budgets: Default::default(),
        digest,
        versions: BTreeMap::new(),
        draft: None,
        nested: BTreeMap::new(),
        script_endpoints: BTreeMap::new(),
        commands,
        command_plans: BTreeMap::new(),
        script_commands: BTreeMap::new(),
        agents: Default::default(),
        agent_plans: Default::default(),
        script_agents: Default::default(),
        prompts: Default::default(),
    };
    plan.versions = super::draft::plan_versions(stores, &plan)
        .await
        .map_err(|e| ResolveError::Store(e.to_string()))?;
    Ok(plan)
}

/// Every command the listed scripts' manifests name, planned as packages, and the manifests.
#[allow(clippy::type_complexity)]
pub(super) async fn script_commands<C: Conn>(
    stores: &Stores<C>,
    scripts: &BTreeMap<Slug, ScriptDef>,
) -> Result<
    (
        BTreeMap<Slug, Arc<EndpointPlan>>,
        BTreeMap<Slug, BTreeSet<Slug>>,
    ),
    ResolveError,
> {
    let mut plans = BTreeMap::new();
    let mut manifests = BTreeMap::new();
    for (slug, script) in scripts {
        for command in &script.commands {
            if !plans.contains_key(command) {
                let plan = command_package(stores, script.scope, command).await?;
                plans.insert(command.clone(), Arc::new(plan));
            }
        }
        if !script.commands.is_empty() {
            manifests.insert(slug.clone(), script.commands.clone());
        }
    }
    Ok((plans, manifests))
}
