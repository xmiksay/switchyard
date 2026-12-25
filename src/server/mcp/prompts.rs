//! `prompts/list` and `prompts/get` (roadmap Fáze 7): the skills an endpoint lists are its MCP
//! prompts — `name` the skill's slug, `description` its own, and `get` one `user` message holding
//! its `SKILL.md` body followed by its files. Who sees them is who may call the endpoint
//! (`resolve_plan`'s `authz::check`); no run is written.

use serde_json::{Value, json};

use crate::resolve::EndpointPlan;

use super::rpc::JsonRpcResponse;

pub(super) fn list(id: Option<Value>, plan: &EndpointPlan) -> JsonRpcResponse {
    let prompts: Vec<Value> = plan
        .prompts
        .iter()
        .map(|(slug, s)| json!({"name": slug.as_str(), "description": s.description}))
        .collect();
    JsonRpcResponse::success(id, json!({ "prompts": prompts }))
}

pub(super) fn get(
    id: Option<Value>,
    plan: &EndpointPlan,
    params: Option<Value>,
) -> JsonRpcResponse {
    let name = params
        .as_ref()
        .and_then(|p| p.get("name"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let Some((_, skill)) = plan.prompts.iter().find(|(slug, _)| slug.as_str() == name) else {
        return JsonRpcResponse::error(id, -32602, format!("Unknown prompt: {name}"));
    };
    let mut text = skill.body.clone();
    for (path, body) in &skill.files {
        text.push_str(&format!("\n\n--- {path} ---\n{body}"));
    }
    JsonRpcResponse::success(
        id,
        json!({
            "description": skill.description,
            "messages": [{"role": "user", "content": {"type": "text", "text": text}}],
        }),
    )
}
