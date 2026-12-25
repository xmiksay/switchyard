//! Builds `runs.definition_snapshot`: the complete compiled slice a tool ran from — the api_call
//! or script, its params, its projection, the service minus credentials, and the folded budgets.
//! A space run also records the version ids it ran on (2c, `runs.versions`), but a personal
//! definition has no versions: for it this blob is the *only* answer to "what did this tool look
//! like when it ran", so an incomplete one silently destroys the audit story — see the module's own tests for what's asserted present.
//!
//! Deliberately its own, self-contained set of JSON builders rather than reusing
//! `resolve::digest`'s (which build near-identical shapes): that module is private to `resolve/`
//! (`mod digest;`, not `pub`), so nothing outside it can call in. Hoisting a shared,
//! `pub(crate)` set of these helpers would remove the duplication; until then the two shape-
//! builders have to be kept in sync by hand.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::model::{
    Access, ApiCall, Budgets, Cardinality, Pagination, Param, ParamLocation, ParamType, Projection,
    ScriptDef, Service,
};
use crate::resolve::EndpointPlan;
use crate::resolve::plan::{PlannedInstance, PlannedTool, ToolTarget};

/// The full definition slice a tool ran from, redaction-safe by construction: nothing here ever
/// touches a credential value — `Service`/`ApiCall` structurally can't hold one (I4), and an
/// instance is recorded only by its authorization's slug and kind.
pub fn build_snapshot(plan: &EndpointPlan, tool: &PlannedTool) -> Value {
    match &tool.target {
        ToolTarget::Method { instance, method } => {
            let planned = plan.method(instance, method);
            json!({
                "kind": "api_call",
                "target_slug": method.as_str(),
                "instance": planned.map(|(i, _)| instance_json(i)),
                "budgets": budgets_json(&tool.budgets),
                "api_call": planned.map(|(_, p)| api_call_json(&p.api_call)),
                "service": planned.map(|(_, p)| service_json(&p.service)),
            })
        }
        ToolTarget::Script(slug) => {
            let script = plan.scripts.get(slug);
            let manifest = plan.script_instances.get(slug).cloned().unwrap_or_default();
            let instances: BTreeMap<String, Value> = manifest
                .iter()
                .filter_map(|slug| {
                    plan.instances.get(slug).map(|i| {
                        let mut v = instance_json(i);
                        v["methods"] = i
                            .methods
                            .iter()
                            .map(|(m, p)| (m.as_str().to_owned(), api_call_json(&p.api_call)))
                            .collect::<serde_json::Map<_, _>>()
                            .into();
                        v["service"] = service_json(&i.service);
                        (slug.as_str().to_owned(), v)
                    })
                })
                .collect();
            json!({
                "kind": "script",
                "target_slug": slug.as_str(),
                "budgets": budgets_json(&tool.budgets),
                "script": script.map(script_json),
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
            "budgets": budgets_json(&tool.budgets),
            "endpoint_digest": plan.nested.get(endpoint).map(|p| p.digest.clone()),
        }),
        // The agent, its skills and its setup instances; never a credential (Fáze 7).
        ToolTarget::Agent(slug) => {
            let agent = plan.agents.get(slug);
            json!({
                "kind": "agent",
                "target_slug": slug.as_str(),
                "agent": agent.map(|a| serde_json::to_value(&a.def.spec).unwrap_or(Value::Null)),
                "skills": agent.map(|a| serde_json::to_value(&a.skills).unwrap_or(Value::Null)),
                "setup": agent.map(|a| a
                    .setup
                    .iter()
                    .map(|(name, i)| (name.clone(), instance_json(i)))
                    .collect::<BTreeMap<_, _>>()),
                "endpoints": plan
                    .nested
                    .iter()
                    .map(|(s, p)| (s.as_str().to_owned(), p.digest.clone()))
                    .collect::<BTreeMap<_, _>>(),
            })
        }
        // The command's definition and its `env_from` instances' shape — never a credential.
        ToolTarget::Command(slug) => {
            let command = plan.commands.get(slug);
            json!({
                "kind": "command",
                "target_slug": slug.as_str(),
                "budgets": budgets_json(&tool.budgets),
                "command": command.map(|c| crate::pack::convert::command_to_pack(&c.def)),
                "env_from": command.map(|c| c
                    .env_from
                    .iter()
                    .map(|(var, i)| (var.clone(), instance_json(i)))
                    .collect::<BTreeMap<_, _>>()),
            })
        }
    }
}

/// An instance's identity and its authorization's *shape* — never a credential.
fn instance_json(i: &PlannedInstance) -> Value {
    json!({
        "slug": i.slug.as_str(),
        "service": i.service.slug.as_str(),
        "origin": i.origin.to_string(),
        "auth": i.auth.label(),
        "authorization": i.auth.authorization().map(|a| a.as_str()),
    })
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

/// `Service` structurally can't carry a credential (I4) — the credential source is the
/// instance's `Authorization`, not here — so serializing every field verbatim is safe.
fn service_json(s: &Service) -> Value {
    json!({
        "slug": s.slug.as_str(),
        "base_url": s.base_url.as_str(),
        "origin_allowlist": s.origin_allowlist.iter().map(|o| o.to_string()).collect::<Vec<_>>(),
        "default_headers": s.default_headers,
        "timeout_ms": s.timeout_ms,
        "max_concurrency": s.max_concurrency,
        "rate_limit_per_min": s.rate_limit_per_min,
        "max_response_bytes": s.max_response_bytes,
    })
}

fn script_json(s: &ScriptDef) -> Value {
    json!({
        "slug": s.slug.as_str(),
        "source": s.source,
        "params": s.params.iter().map(param_json).collect::<Vec<_>>(),
        "instances": s.instances.iter().map(|i| i.as_str()).collect::<Vec<_>>(),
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

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;
    use crate::http::UrlTemplate;
    use crate::model::{Origin, Slug};
    use crate::resolve::plan::PlannedApiCall;

    fn service() -> Service {
        let base_url: url::Url = "https://svc.example.com/".parse().unwrap();
        Service {
            scope: crate::model::Scope::Space,
            slug: "svc".parse().unwrap(),
            base_url: base_url.clone(),
            origin_allowlist: BTreeSet::from([Origin::of(&base_url).unwrap()]),
            default_headers: BTreeMap::new(),
            timeout_ms: 5_000,
            max_concurrency: 4,
            rate_limit_per_min: None,
            max_response_bytes: 1_000_000,
        }
    }

    fn api_call() -> ApiCall {
        ApiCall {
            scope: crate::model::Scope::Space,
            slug: "call-a".parse().unwrap(),
            service_slug: "svc".parse().unwrap(),
            method: http::Method::GET,
            path_template: "/things".to_owned(),
            query_fixed: BTreeMap::new(),
            body_template: None,
            access: Access::Read,
            idempotent: true,
            projection: None,
            pagination: Pagination::None,
            timeout_ms: None,
            max_response_bytes: None,
            params: vec![],
            description: None,
        }
    }

    fn plan_with_api_call() -> (EndpointPlan, PlannedTool) {
        let svc = service();
        let call = api_call();
        let planned = PlannedApiCall {
            url_template: UrlTemplate::parse(&call.path_template).unwrap(),
            origin: Origin::of(&svc.base_url).unwrap(),
            api_call: call.clone(),
            service: svc,
            projection: None,
        };
        let plan = EndpointPlan::for_tests(
            "ep",
            vec![PlannedInstance::for_tests("crm", vec![planned])],
            vec![],
        );
        let tool = plan.tools[0].clone();
        (plan, tool)
    }

    #[test]
    fn api_call_snapshot_carries_the_full_compiled_slice() {
        let (plan, tool) = plan_with_api_call();
        let snapshot = build_snapshot(&plan, &tool);
        assert_eq!(snapshot["kind"], json!("api_call"));
        assert_eq!(snapshot["api_call"]["slug"], json!("call-a"));
        assert_eq!(snapshot["service"]["slug"], json!("svc"));
        assert!(snapshot["budgets"].is_object());
    }

    #[test]
    fn no_field_in_a_service_snapshot_can_ever_be_a_credential_value() {
        // Structural check: `service_json` only ever reads fields `Service` actually has, and
        // that type has no credential-shaped field to begin with (I4) — this test pins the
        // *set* of keys emitted, so a future field addition to `Service` can't silently start
        // leaking through here unnoticed.
        let snapshot = service_json(&service());
        let keys: BTreeSet<&str> = snapshot
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            BTreeSet::from([
                "slug",
                "base_url",
                "origin_allowlist",
                "default_headers",
                "timeout_ms",
                "max_concurrency",
                "rate_limit_per_min",
                "max_response_bytes",
            ])
        );
    }

    #[test]
    fn script_snapshot_includes_its_manifest_instances_and_their_methods() {
        let svc = service();
        let call = api_call();
        let planned = PlannedApiCall {
            url_template: UrlTemplate::parse(&call.path_template).unwrap(),
            origin: Origin::of(&svc.base_url).unwrap(),
            api_call: call.clone(),
            service: svc,
            projection: None,
        };
        let script_slug: Slug = "script-a".parse().unwrap();
        let script = ScriptDef {
            scope: crate::model::Scope::Space,
            slug: script_slug.clone(),
            source: "()".to_owned(),
            params: vec![],
            instances: BTreeSet::from(["crm".parse().unwrap()]),
            budgets: Budgets::default(),
            description: None,
            endpoints: Default::default(),
            commands: Default::default(),
            agents: Default::default(),
        };
        let plan = EndpointPlan::for_tests(
            "ep",
            vec![PlannedInstance::for_tests("crm", vec![planned])],
            vec![script],
        );
        let tool = plan.tool("script-a").unwrap().clone();

        let snapshot = build_snapshot(&plan, &tool);
        assert_eq!(snapshot["kind"], json!("script"));
        assert_eq!(snapshot["script"]["slug"], json!("script-a"));
        assert_eq!(
            snapshot["instances"]["crm"]["methods"]["call-a"]["slug"],
            json!("call-a")
        );
        assert_eq!(snapshot["instances"]["crm"]["auth"], json!("none"));
    }
}
