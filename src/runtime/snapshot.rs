//! Builds `runs.definition_snapshot`: the complete slice a tool ran from — the api_call or
//! script, its params, its projection, the service minus credentials, its instances and the
//! folded budgets. A space run also records the version ids it ran on (2c, `runs.versions`), but
//! a personal definition has no versions: for it this blob is the *only* answer to "what did this
//! tool look like when it ran". Built from the same pack slice the plan digest hashes
//! (`resolve::slice`), so the two never drift.

use serde_json::{Value, json};

use crate::resolve::EndpointPlan;
use crate::resolve::plan::{PlannedTool, ToolTarget};
use crate::resolve::slice;

/// The full definition slice a tool ran from, redaction-safe by construction: nothing here ever
/// touches a credential value — `Service`/`ApiCall` structurally can't hold one (I4), and an
/// instance is recorded only by its authorization's slug and kind.
pub fn build_snapshot(plan: &EndpointPlan, tool: &PlannedTool) -> Value {
    let budgets = slice::budgets(&tool.budgets);
    match &tool.target {
        ToolTarget::Method { instance, method } => {
            let planned = plan.method(instance, method);
            json!({
                "kind": "api_call",
                "target_slug": method.as_str(),
                "instance": planned.map(|(i, _)| slice::instance(i)),
                "budgets": budgets,
                "api_call": planned.map(|(_, p)| slice::api_call(&p.api_call)),
                "service": planned.map(|(_, p)| slice::service(&p.service)),
            })
        }
        ToolTarget::Script(slug) => {
            let manifest = plan.script_instances.get(slug).cloned().unwrap_or_default();
            let instances: serde_json::Map<String, Value> = manifest
                .iter()
                .filter_map(|s| {
                    let i = plan.instances.get(s)?;
                    Some((s.as_str().to_owned(), slice::instance(i)))
                })
                .collect();
            json!({
                "kind": "script",
                "target_slug": slug.as_str(),
                "budgets": budgets,
                "script": plan.scripts.get(slug).map(slice::script),
                "instances": instances,
            })
        }
        // The child run on the nested endpoint records the definition it ran; the parent
        // records only what it handed over, and the nested plan's digest.
        ToolTarget::Nested {
            endpoint,
            tool: inner,
        } => json!({
            "kind": "endpoint",
            "target_slug": endpoint.as_str(),
            "tool": inner,
            "budgets": budgets,
            "endpoint_digest": plan.nested.get(endpoint).map(|p| p.digest.clone()),
        }),
        // The agent, its skills and setup instances, and the endpoints it was planned with —
        // a run token reaches exactly those (`definition_snapshot->'endpoints'`, Fáze 7).
        ToolTarget::Agent(slug) => json!({
            "kind": "agent",
            "target_slug": slug.as_str(),
            "agent": plan.agents.get(slug).map(slice::agent),
            "endpoints": slice::digests(&plan.nested),
        }),
        ToolTarget::Command(slug) => json!({
            "kind": "command",
            "target_slug": slug.as_str(),
            "budgets": budgets,
            "command": plan.commands.get(slug).map(slice::command),
        }),
    }
}

#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod tests;
