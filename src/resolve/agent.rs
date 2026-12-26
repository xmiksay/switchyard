//! An agent as a package of its own (roadmap Fáze 7, design §7.1): the agent as the only tool,
//! the endpoints it reaches over MCP planned in full as `nested` (the same code as nesting), its
//! skills, its setup instances (`token`/`app`, I5 against the checkout URL).
//!
//! **An agent has no rights of a user** (Rozhodnutí 7): nothing it reaches — directly or through
//! nested endpoints — may be a `delegated` instance (`trigger::check::delegated_reach`), and a
//! space agent never reaches anything personal (`authz::scope_rules`). This is checked on every
//! plan: a save, an approval (`versioning::validate_space`) and every start.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::agent::{AgentDef, SkillSpec};
use crate::model::{Access, CommandParam, Scope, ScriptDef, Slug};
use crate::store::{Conn, Stores};

use super::ResolveError;
use super::plan::{EndpointPlan, PlanKind, PlannedInstance, PlannedTool, ToolTarget};

/// An agent ready to run.
#[derive(Debug, Clone)]
pub struct PlannedAgent {
    pub def: AgentDef,
    pub params: Vec<CommandParam>,
    /// Skill slug → spec, as the workspace renders them.
    pub skills: BTreeMap<String, SkillSpec>,
    /// Instance slug → planned, for its setup steps.
    pub setup: BTreeMap<String, PlannedInstance>,
}

fn invalid(agent: &Slug, message: impl Into<String>) -> ResolveError {
    ResolveError::Agent {
        agent: agent.as_str().to_owned(),
        message: message.into(),
    }
}

fn store(e: crate::store::StoreError) -> ResolveError {
    ResolveError::Store(e.to_string())
}

/// The input of an agent run: free-text `prompt`, an optional `skill` call and typed `vars`.
pub fn input_schema(agent: &PlannedAgent) -> Value {
    let vars = crate::schema::input_schema(
        &agent
            .params
            .iter()
            .map(|p| p.param.clone())
            .collect::<Vec<_>>(),
    );
    let skills: Vec<&String> = agent.skills.keys().collect();
    let mut skill = json!({"type": "string", "description": "Start with /<skill>."});
    if !skills.is_empty() {
        skill["enum"] = json!(skills);
    }
    json!({
        "type": "object",
        "properties": {
            "prompt": {"type": "string", "description": "Data for the agent, given as <input>."},
            "skill": skill,
            "vars": vars,
        },
        "additionalProperties": false,
    })
}

/// Agent `slug` of `scope` as a package (`PlanKind::Agent`).
pub async fn agent_package<C: Conn>(
    stores: &Stores<C>,
    scope: Scope,
    slug: &Slug,
) -> Result<EndpointPlan, ResolveError> {
    let not_found = || ResolveError::AgentNotFound {
        agent: slug.as_str().to_owned(),
    };
    if stores.agent().scope_of(slug).await.map_err(store)? != Some(scope) {
        return Err(not_found());
    }
    let def = stores
        .agent()
        .get(scope, slug)
        .await
        .map_err(store)?
        .ok_or_else(not_found)?;
    let max = crate::agent::check::PACK_MAX_BUDGET_USD;
    if let Some(problem) = crate::agent::check::check_agent(&def.spec, max)
        .into_iter()
        .next()
    {
        return Err(invalid(slug, problem));
    }
    if def.spec.runner.image.is_some() && !scope.is_space() {
        return Err(invalid(
            slug,
            crate::model::runner::PERSONAL_IMAGE.to_owned(),
        ));
    }
    let params = def.spec.params().map_err(|e| invalid(slug, e))?;
    let mut skills = BTreeMap::new();
    for s in &def.spec.skills {
        let parsed: Slug = s
            .parse()
            .map_err(|_| invalid(slug, format!("skill {s:?}")))?;
        let skill = stores
            .skill()
            .get(scope, &parsed)
            .await
            .map_err(store)?
            .ok_or_else(|| invalid(slug, format!("skill {s:?} does not exist")))?;
        skills.insert(s.clone(), skill.spec);
    }
    let setup = super::setup::plan_setup(stores, scope, "agent", &def.spec.setup, |m| {
        invalid(slug, m)
    })
    .await?;
    let mut nested: BTreeMap<Slug, Arc<EndpointPlan>> = BTreeMap::new();
    for e in &def.spec.endpoints {
        let ep: Slug = e
            .parse()
            .map_err(|_| invalid(slug, format!("endpoint {e:?}")))?;
        let plan = super::nested_plan(stores, slug, scope, &ep, &mut Vec::new()).await?;
        let reach = crate::trigger::check::delegated_reach(&plan);
        if !reach.is_empty() {
            let names: Vec<&str> = reach.iter().map(Slug::as_str).collect();
            return Err(invalid(
                slug,
                format!(
                    "endpoint {e:?} reaches delegated instance(s) {names:?}; an agent has no \
                     user's rights"
                ),
            ));
        }
        nested.insert(ep, Arc::new(plan));
    }
    let planned = PlannedAgent {
        def,
        params,
        skills,
        setup,
    };
    let tool = PlannedTool {
        name: slug.as_str().to_owned(),
        input_schema: input_schema(&planned),
        target: ToolTarget::Agent(slug.clone()),
        budgets: Default::default(),
        gate: Default::default(),
    };
    let digest = super::digest::compute_agent(&planned, &nested);
    let mut plan = EndpointPlan {
        scope,
        slug: slug.clone(),
        kind: PlanKind::Agent,
        write_ceiling: Access::Write,
        instructions: None,
        tools: vec![tool],
        instances: BTreeMap::new(),
        broken_instances: Default::default(),
        scripts: BTreeMap::new(),
        script_instances: BTreeMap::new(),
        origins: Default::default(),
        budgets: Default::default(),
        digest,
        versions: BTreeMap::new(),
        draft: None,
        nested,
        script_endpoints: BTreeMap::new(),
        commands: BTreeMap::new(),
        command_plans: BTreeMap::new(),
        script_commands: BTreeMap::new(),
        agents: BTreeMap::from([(slug.clone(), planned)]),
        agent_plans: BTreeMap::new(),
        script_agents: BTreeMap::new(),
        prompts: Default::default(),
    };
    plan.versions = super::draft::plan_versions(stores, &plan)
        .await
        .map_err(store)?;
    Ok(plan)
}

/// Every agent the listed scripts' manifests name, planned as packages, and the manifests.
#[allow(clippy::type_complexity)]
pub(super) async fn script_agents<C: Conn>(
    stores: &Stores<C>,
    scripts: &BTreeMap<Slug, ScriptDef>,
) -> Result<
    (
        BTreeMap<Slug, Arc<EndpointPlan>>,
        BTreeMap<Slug, std::collections::BTreeSet<Slug>>,
    ),
    ResolveError,
> {
    let mut plans = BTreeMap::new();
    let mut manifests = BTreeMap::new();
    for (slug, script) in scripts {
        for agent in &script.agents {
            if !plans.contains_key(agent) {
                let plan = agent_package(stores, script.scope, agent).await?;
                plans.insert(agent.clone(), Arc::new(plan));
            }
        }
        if !script.agents.is_empty() {
            manifests.insert(slug.clone(), script.agents.clone());
        }
    }
    Ok((plans, manifests))
}
