//! The static check of a trigger (roadmap Fáze 3): over the plan of its target script — the
//! script as a package — before it is saved or enabled, on every approval, and on every fire.
//! A problem is a message naming what is wrong; none means the trigger may fire.
//!
//! - a hook's script must accept `{}` (a hook passes no arguments; the delivery is `event()`), a
//!   schedule's script its `args`;
//! - nothing the script can reach — its manifest's instances, and every instance of every
//!   endpoint its `endpoint()` manifest names, recursively and conservatively whole — may use a
//!   `delegated` authorization, unless a personal trigger runs on its owner's trigger grant: a
//!   trigger has no user whose identity a delegation could carry.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::model::{Slug, TriggerKind};
use crate::resolve::EndpointPlan;
use crate::resolve::plan::PlannedAuth;

/// Every instance `plan` can reach whose authorization is `delegated`.
pub fn delegated_reach(plan: &EndpointPlan) -> BTreeSet<Slug> {
    let mut out: BTreeSet<Slug> = plan
        .instances
        .iter()
        .filter(|(_, i)| matches!(i.auth, PlannedAuth::Delegated { .. }))
        .map(|(slug, _)| slug.clone())
        .collect();
    for nested in plan.nested.values() {
        out.extend(delegated_reach(nested));
    }
    out
}

/// The problems of a trigger of `kind` over its script's package `plan`. `args` are a
/// schedule's; `delegation` says whether the run will carry its owner's trigger grant.
pub fn check(
    plan: &EndpointPlan,
    kind: TriggerKind,
    args: &Value,
    delegation: bool,
) -> Vec<String> {
    let mut problems = Vec::new();
    let script = plan.scripts.get(&plan.slug);
    match script {
        None => problems.push(format!("script {:?} is not planned", plan.slug.as_str())),
        Some(s) => {
            let args = match kind {
                TriggerKind::Hook => json!({}),
                TriggerKind::Schedule => args.clone(),
            };
            if let Err(e) = crate::schema::bind_args(&s.params, &args) {
                problems.push(match kind {
                    TriggerKind::Hook => format!(
                        "script {:?} needs arguments a hook does not pass: {e}",
                        plan.slug.as_str()
                    ),
                    TriggerKind::Schedule => {
                        format!(
                            "the arguments do not fit script {:?}: {e}",
                            plan.slug.as_str()
                        )
                    }
                });
            }
        }
    }
    let delegated = delegated_reach(plan);
    if !delegated.is_empty() && !delegation {
        let names: Vec<&str> = delegated.iter().map(Slug::as_str).collect();
        problems.push(format!(
            "script {:?} reaches delegated instance(s) {}, which a trigger has no user for{}",
            plan.slug.as_str(),
            names.join(", "),
            if plan.scope.is_space() {
                ""
            } else {
                " (allow your triggers to act as you: trigger grant)"
            }
        ));
    }
    problems
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::model::{
        Access, ApiCall, Budgets, DelegatedFlow, Origin, Pagination, Param, ParamLocation,
        ParamType, Scope, ScriptDef, Service,
    };
    use crate::resolve::plan::{PlannedApiCall, PlannedInstance};

    fn slug(s: &str) -> Slug {
        s.parse().unwrap()
    }

    fn instance(name: &str) -> PlannedInstance {
        let base_url: url::Url = "https://api.example.com".parse().unwrap();
        let service = Service {
            scope: Scope::Space,
            slug: slug("svc"),
            base_url: base_url.clone(),
            origin_allowlist: [Origin::of(&base_url).unwrap()].into(),
            default_headers: Default::default(),
            timeout_ms: 1000,
            max_concurrency: 1,
            rate_limit_per_min: None,
            max_response_bytes: 1000,
        };
        let call = ApiCall {
            scope: Scope::Space,
            slug: slug("get"),
            service_slug: slug("svc"),
            method: http::Method::GET,
            path_template: "/".into(),
            query_fixed: Default::default(),
            body_template: None,
            access: Access::Read,
            idempotent: true,
            projection: None,
            pagination: Pagination::None,
            timeout_ms: None,
            max_response_bytes: None,
            params: vec![],
            description: None,
        };
        let planned = PlannedApiCall {
            origin: Origin::of(&base_url).unwrap(),
            url_template: crate::http::UrlTemplate::parse("/").unwrap(),
            projection: None,
            api_call: call,
            service,
        };
        PlannedInstance::for_tests(name, vec![planned])
    }

    fn script(name: &str, required: bool) -> ScriptDef {
        ScriptDef {
            scope: Scope::Space,
            slug: slug(name),
            source: "1".into(),
            params: vec![Param {
                name: "n".into(),
                location: ParamLocation::Local,
                ty: ParamType::Integer,
                required,
                default: None,
                fixed: None,
                enum_values: None,
                description: None,
                position: 0,
            }],
            instances: [slug("crm")].into(),
            endpoints: Default::default(),
            commands: Default::default(),
            agents: Default::default(),
            budgets: Budgets::default(),
            description: None,
        }
    }

    fn package(inst: PlannedInstance, required: bool) -> EndpointPlan {
        EndpointPlan::for_tests("sync", vec![inst], vec![script("sync", required)])
    }

    fn delegate(mut i: PlannedInstance) -> PlannedInstance {
        i.auth = PlannedAuth::Delegated {
            authorization: slug("me"),
            id: uuid::Uuid::nil(),
            flow: DelegatedFlow::Obo,
            scopes: vec![],
            audience: None,
        };
        i
    }

    #[test]
    fn a_clean_script_passes() {
        let plan = package(instance("crm"), false);
        assert!(check(&plan, TriggerKind::Hook, &json!({}), false).is_empty());
        assert!(check(&plan, TriggerKind::Schedule, &json!({"n": 3}), false).is_empty());
    }

    #[test]
    fn a_hook_needs_a_script_that_takes_no_arguments() {
        let plan = package(instance("crm"), true);
        assert_eq!(check(&plan, TriggerKind::Hook, &json!({}), false).len(), 1);
        assert!(check(&plan, TriggerKind::Schedule, &json!({"n": 1}), false).is_empty());
        assert_eq!(
            check(&plan, TriggerKind::Schedule, &json!({"n": "x"}), false).len(),
            1
        );
    }

    #[test]
    fn a_delegated_instance_anywhere_is_a_problem_without_the_grant() {
        let plan = package(delegate(instance("crm")), false);
        let problems = check(&plan, TriggerKind::Hook, &json!({}), false);
        assert!(problems[0].contains("crm"), "{problems:?}");
        assert!(check(&plan, TriggerKind::Hook, &json!({}), true).is_empty());

        // Through an endpoint the script calls, however deep.
        let mut outer = package(instance("crm"), false);
        let mut middle = EndpointPlan::for_tests("b", vec![], vec![]);
        middle.nested.insert(
            slug("c"),
            Arc::new(EndpointPlan::for_tests(
                "c",
                vec![delegate(instance("deep"))],
                vec![],
            )),
        );
        outer.nested.insert(slug("b"), Arc::new(middle));
        assert_eq!(
            delegated_reach(&outer).into_iter().collect::<Vec<_>>(),
            vec![slug("deep")]
        );
    }
}
