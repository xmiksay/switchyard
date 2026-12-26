//! `EndpointPlan::digest`: sha256 (hex) over the canonical pack slice (`resolve::slice`) of every
//! definition a plan was built from — never the compiled `resolve::plan` structures, so a
//! recompile of an unchanged definition gives the same digest. Optional parts (nested plans,
//! commands, agents, prompts) add keys only when present.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::{Value, json};

use crate::model::{ScriptDef, Slug};
use crate::pack::convert::access_to_str;

use super::EndpointPlan;
use super::command::PlannedCommand;
use super::plan::{PlannedInstance, PlannedTool, ToolTarget};
use super::slice;

type Plans = BTreeMap<Slug, Arc<EndpointPlan>>;

pub fn compute(
    endpoint: &crate::model::EndpointDef,
    instances: &BTreeMap<Slug, PlannedInstance>,
    broken_instances: &BTreeSet<Slug>,
    scripts: &BTreeMap<Slug, ScriptDef>,
    tools: &[PlannedTool],
    nested: &Plans,
    (commands, command_plans): (&BTreeMap<Slug, PlannedCommand>, &Plans),
) -> String {
    let mut v = json!({
        "endpoint": endpoint.slug.as_str(),
        "write_ceiling": access_to_str(endpoint.write_ceiling),
        "budgets": slice::budgets(&endpoint.budgets),
        "instances": map(instances, slice::instance),
        "broken_instances": broken_instances.iter().map(Slug::as_str).collect::<Vec<_>>(),
        "scripts": map(scripts, slice::script),
        "tools": tools
            .iter()
            .map(|t| (t.name.clone(), tool(t)))
            .collect::<BTreeMap<_, _>>(),
    });
    if !nested.is_empty() {
        v["nested"] = slice::digests(nested);
    }
    if !commands.is_empty() {
        v["commands"] = map(commands, slice::command);
    }
    if !command_plans.is_empty() {
        v["command_plans"] = slice::digests(command_plans);
    }
    slice::sha(&v)
}

fn map<T>(items: &BTreeMap<Slug, T>, f: impl Fn(&T) -> Value) -> Value {
    items
        .iter()
        .map(|(slug, x)| (slug.as_str().to_owned(), f(x)))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// A command package's digest (`resolve::command::command_package`).
pub fn compute_package(commands: &BTreeMap<Slug, PlannedCommand>) -> String {
    slice::sha(&json!({"package": "command", "commands": map(commands, slice::command)}))
}

/// An agent package's digest: the agent and the digests of the endpoints it reaches.
pub fn compute_agent(agent: &super::agent::PlannedAgent, nested: &Plans) -> String {
    slice::sha(&json!({
        "package": "agent",
        "agent": slice::agent(agent),
        "endpoints": slice::digests(nested),
    }))
}

/// A plan's digest folded with the agent packages its scripts may start (unchanged without).
pub fn with_agents(digest: String, agents: &Plans) -> String {
    if agents.is_empty() {
        return digest;
    }
    slice::sha(&json!({"plan": digest, "agent_plans": slice::digests(agents)}))
}

/// A plan's digest folded with the skills it offers as prompts (unchanged without).
pub fn with_prompts(digest: String, prompts: &BTreeMap<Slug, crate::agent::SkillSpec>) -> String {
    if prompts.is_empty() {
        return digest;
    }
    let prompts: BTreeMap<&str, &crate::agent::SkillSpec> =
        prompts.iter().map(|(s, p)| (s.as_str(), p)).collect();
    slice::sha(&json!({"plan": digest, "prompts": prompts}))
}

fn tool(t: &PlannedTool) -> Value {
    let target = match &t.target {
        ToolTarget::Method { instance, method } => {
            format!("method:{}.{}", instance.as_str(), method.as_str())
        }
        ToolTarget::Script(slug) => format!("script:{}", slug.as_str()),
        ToolTarget::Nested { endpoint, tool } => format!("endpoint:{}.{tool}", endpoint.as_str()),
        ToolTarget::Command(slug) => format!("command:{}", slug.as_str()),
        ToolTarget::Agent(slug) => format!("agent:{}", slug.as_str()),
    };
    json!({
        "target": target,
        "input_schema": t.input_schema,
        "budgets": slice::budgets(&t.budgets),
    })
}
