//! `EndpointPlan::digest`: sha256 (hex) over the canonical JSON of every definition a plan was
//! built from. Deliberately built from the raw [`crate::model`] types, not the compiled
//! `resolve::plan` structures (`http::UrlTemplate`, `serde_json_path::JsonPath` — neither
//! implements `Serialize`) — the digest answers "did the *definition* change", and a
//! recompile of an unchanged definition must produce the same digest.
//!
//! Every collection walked here is a `BTreeMap`/iterated in a stable order (stable order), and
//! `serde_json`'s `Map` is never built with `preserve_order` crate-wide, so
//! `serde_json::to_vec` on the snapshot below is byte-stable across runs.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::model::{
    Access, ApiCall, Budgets, Cardinality, Pagination, Param, ParamLocation, ParamType, Projection,
    ScriptDef, Slug,
};
use crate::store::sha256_hex;

use super::plan::{PlannedAuth, PlannedInstance, PlannedTool, ToolTarget};

pub fn compute(
    endpoint: &crate::model::EndpointDef,
    instances: &BTreeMap<Slug, PlannedInstance>,
    broken_instances: &BTreeSet<Slug>,
    scripts: &BTreeMap<Slug, ScriptDef>,
    tools: &[PlannedTool],
    nested: &BTreeMap<Slug, std::sync::Arc<super::EndpointPlan>>,
    (commands, command_plans): (
        &BTreeMap<Slug, super::command::PlannedCommand>,
        &BTreeMap<Slug, std::sync::Arc<super::EndpointPlan>>,
    ),
) -> String {
    let mut snapshot = json!({
        "endpoint": endpoint.slug.as_str(),
        "write_ceiling": access_str(endpoint.write_ceiling),
        "budgets": budgets_json(&endpoint.budgets),
        "instances": instances
            .iter()
            .map(|(slug, i)| (slug.as_str().to_owned(), instance_json(i)))
            .collect::<BTreeMap<_, _>>(),
        "broken_instances": broken_instances.iter().map(Slug::as_str).collect::<Vec<_>>(),
        "scripts": scripts
            .iter()
            .map(|(slug, s)| (slug.as_str().to_owned(), script_json(s)))
            .collect::<BTreeMap<_, _>>(),
        "tools": tools
            .iter()
            .map(|t| (t.name.clone(), tool_json(t)))
            .collect::<BTreeMap<_, _>>(),
    });
    // Only plans that nest anything carry the key, so every other plan's digest is unchanged.
    if !nested.is_empty() {
        snapshot["nested"] = nested
            .iter()
            .map(|(slug, p)| (slug.as_str().to_owned(), json!(p.digest)))
            .collect::<serde_json::Map<_, _>>()
            .into();
    }
    // Likewise only plans with commands (Fáze 4) carry these keys.
    if !commands.is_empty() {
        snapshot["commands"] = commands_json(commands);
    }
    if !command_plans.is_empty() {
        snapshot["command_plans"] = command_plans
            .iter()
            .map(|(slug, p)| (slug.as_str().to_owned(), json!(p.digest)))
            .collect::<serde_json::Map<_, _>>()
            .into();
    }
    finish(&snapshot)
}

/// A command package's digest (`resolve::command::command_package`).
pub fn compute_package(commands: &BTreeMap<Slug, super::command::PlannedCommand>) -> String {
    finish(&json!({"package": "command", "commands": commands_json(commands)}))
}

/// An agent package's digest (`resolve::agent::agent_package`): the agent, its skills, its setup
/// instances and the digests of the endpoints it reaches.
pub fn compute_agent(
    agent: &super::agent::PlannedAgent,
    nested: &BTreeMap<Slug, std::sync::Arc<super::EndpointPlan>>,
) -> String {
    let setup: BTreeMap<_, _> = agent
        .setup
        .iter()
        .map(|(name, i)| (name.clone(), instance_json(i)))
        .collect();
    let endpoints: BTreeMap<_, _> = nested
        .iter()
        .map(|(slug, p)| (slug.as_str().to_owned(), p.digest.clone()))
        .collect();
    finish(&json!({
        "package": "agent",
        "agent": serde_json::to_value(&agent.def.spec).unwrap_or(Value::Null),
        "skills": serde_json::to_value(&agent.skills).unwrap_or(Value::Null),
        "setup": setup,
        "endpoints": endpoints,
    }))
}

/// A plan's digest folded with the agent packages its scripts may start (unchanged without).
pub fn with_agents(
    digest: String,
    agents: &BTreeMap<Slug, std::sync::Arc<super::EndpointPlan>>,
) -> String {
    if agents.is_empty() {
        return digest;
    }
    let agents: BTreeMap<_, _> = agents
        .iter()
        .map(|(s, p)| (s.as_str().to_owned(), p.digest.clone()))
        .collect();
    finish(&json!({"plan": digest, "agent_plans": agents}))
}

/// A plan's digest folded with the skills it offers as prompts (unchanged without).
pub fn with_prompts(digest: String, prompts: &BTreeMap<Slug, crate::agent::SkillSpec>) -> String {
    if prompts.is_empty() {
        return digest;
    }
    let prompts: BTreeMap<_, _> = prompts
        .iter()
        .map(|(s, p)| {
            (
                s.as_str().to_owned(),
                serde_json::to_value(p).unwrap_or(Value::Null),
            )
        })
        .collect();
    finish(&json!({"plan": digest, "prompts": prompts}))
}

fn finish(snapshot: &Value) -> String {
    let canonical = serde_json::to_vec(snapshot)
        .expect("snapshot is built entirely from json! over already-valid model values");
    sha256_hex(&canonical)
}

/// A command's definition plus the shape of each `env_from` instance (never a secret).
fn commands_json(commands: &BTreeMap<Slug, super::command::PlannedCommand>) -> Value {
    commands
        .iter()
        .map(|(slug, c)| {
            let def = crate::pack::convert::command_to_pack(&c.def);
            let env_from: BTreeMap<_, _> = c
                .env_from
                .iter()
                .map(|(var, i)| (var.clone(), instance_json(i)))
                .collect();
            let setup: BTreeMap<_, _> = c
                .setup
                .iter()
                .map(|(name, i)| (name.clone(), instance_json(i)))
                .collect();
            (
                slug.as_str().to_owned(),
                json!({"def": serde_json::to_value(def).unwrap_or(Value::Null), "env_from": env_from, "setup": setup}),
            )
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

fn access_str(a: Access) -> &'static str {
    match a {
        Access::Read => "read",
        Access::Write => "write",
    }
}

fn param_type_str(t: ParamType) -> &'static str {
    match t {
        ParamType::String => "string",
        ParamType::Integer => "integer",
        ParamType::Number => "number",
        ParamType::Boolean => "boolean",
        ParamType::StringArray => "string_array",
    }
}

fn param_location_json(l: &ParamLocation) -> Value {
    match l {
        ParamLocation::Path => json!("path"),
        ParamLocation::Query => json!("query"),
        ParamLocation::Header => json!("header"),
        ParamLocation::Body(pointer) => json!({"body": pointer.to_string()}),
        ParamLocation::Local => json!("local"),
    }
}

fn param_json(p: &Param) -> Value {
    json!({
        "name": p.name,
        "location": param_location_json(&p.location),
        "ty": param_type_str(p.ty),
        "required": p.required,
        "default": p.default,
        "fixed": p.fixed,
        "enum_values": p.enum_values,
        "position": p.position,
    })
}

fn pagination_json(p: &Pagination) -> Value {
    match p {
        Pagination::None => json!({"kind": "none"}),
        Pagination::Cursor {
            next_cursor_path,
            query_param,
        } => json!({
            "kind": "cursor",
            "next_cursor_path": next_cursor_path.to_string(),
            "query_param": query_param,
        }),
    }
}

fn projection_json(p: &Projection) -> Value {
    json!({
        "fields": p.fields.iter().map(|f| json!({
            "name": f.name,
            "path": f.path,
            "cardinality": match f.cardinality {
                Cardinality::One => "one",
                Cardinality::Many => "many",
            },
            "coerce": f.coerce.map(param_type_str),
        })).collect::<Vec<_>>(),
    })
}

fn api_call_json(c: &ApiCall) -> Value {
    json!({
        "slug": c.slug.as_str(),
        "service_slug": c.service_slug.as_str(),
        "method": c.method.as_str(),
        "path_template": c.path_template,
        "query_fixed": c.query_fixed,
        "body_template": c.body_template,
        "access": access_str(c.access),
        "idempotent": c.idempotent,
        "projection": c.projection.as_ref().map(projection_json),
        "pagination": pagination_json(&c.pagination),
        "timeout_ms": c.timeout_ms,
        "max_response_bytes": c.max_response_bytes,
        "params": c.params.iter().map(param_json).collect::<Vec<_>>(),
    })
}

/// An instance's definition: its service, its authorization's *shape* (never a secret) and its
/// methods.
fn instance_json(i: &PlannedInstance) -> Value {
    let auth = match &i.auth {
        PlannedAuth::None => json!({"kind": "none"}),
        PlannedAuth::Token { authorization, .. } => {
            json!({"kind": "token", "authorization": authorization.as_str()})
        }
        PlannedAuth::App {
            authorization,
            app,
            scopes,
            ..
        } => json!({
            "kind": "app", "authorization": authorization.as_str(), "app": app.as_str(),
            "scopes": scopes,
        }),
        PlannedAuth::Delegated {
            authorization,
            flow,
            scopes,
            audience,
            ..
        } => json!({
            "kind": "delegated", "authorization": authorization.as_str(), "flow": flow.as_str(),
            "scopes": scopes, "audience": audience,
        }),
    };
    json!({
        "service": i.service.slug.as_str(),
        "origin": i.origin.to_string(),
        "auth": auth,
        "methods": i.methods
            .iter()
            .map(|(slug, c)| (slug.as_str().to_owned(), api_call_json(&c.api_call)))
            .collect::<BTreeMap<_, _>>(),
    })
}

fn script_json(s: &ScriptDef) -> Value {
    json!({
        "slug": s.slug.as_str(),
        "source": s.source,
        "params": s.params.iter().map(param_json).collect::<Vec<_>>(),
        "instances": s.instances.iter().map(|i| i.as_str()).collect::<Vec<_>>(),
        "endpoints": s.endpoints.iter().map(|e| e.as_str()).collect::<Vec<_>>(),
        "budgets": budgets_json(&s.budgets),
        "description": s.description,
    })
}

fn budgets_json(b: &Budgets) -> Value {
    json!({
        "max_calls": b.max_calls,
        "max_bytes": b.max_bytes,
        "wall_clock_ms": b.wall_clock.map(|d| d.as_millis() as u64),
        "max_pages": b.max_pages,
        "max_concurrency": b.max_concurrency,
    })
}

fn tool_json(t: &PlannedTool) -> Value {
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
        "budgets": budgets_json(&t.budgets),
    })
}
