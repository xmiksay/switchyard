//! Shared plan/script builders for `tests/script.rs` — split out purely to keep that file under
//! the workspace's 400-line cap, mirroring `tests/fixture/harness.rs`'s own reason for existing.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use switchyard::http::{SsrfPolicy, UrlTemplate};
use switchyard::model::{
    Access, ApiCall, Budgets, Origin, Pagination, Param, ParamLocation, ParamType, Scope,
    ScriptDef, Slug,
};
use switchyard::resolve::EndpointPlan;
use switchyard::resolve::plan::{PlannedApiCall, PlannedInstance, PlannedTool, ToolTarget};
use switchyard::runtime::budget::BudgetMeter;
use switchyard::runtime::credentials::RunCredentials;
use switchyard::runtime::dispatch::{self, CallBudget, CallName, DispatchContext, DispatchError};
use switchyard::runtime::fanout::ConcurrencyLimits;
use switchyard::script::{RunScriptError, ScriptHost, StateAccess, run_script};

use crate::fixture::Fixture;
use crate::fixture::harness::{service_for, slug};

/// One api_call `item` (`path_template: "/items/{id}"`), a method of instance `items` in
/// `script_slug`'s manifest — the shape every test in `tests/script.rs` shares. `id` is a `Path` param so each
/// batch item's own args can steer it to a distinct fixture route, which is what lets a test
/// control per-item timing/content despite `api_many` always naming the same alias. `q` (no
/// default) and `limit` (default `"10"`, so every request carries `?limit=10` unless overridden)
/// are optional query params, for the tests that pass them `()`.
pub fn plan_with_script(fixture: &Fixture, script_slug: &Slug) -> EndpointPlan {
    let service = service_for(fixture);
    let call = ApiCall {
        scope: Scope::Space,
        slug: slug("item"),
        service_slug: service.slug.clone(),
        method: ::http::Method::GET,
        path_template: "/items/{id}".to_owned(),
        query_fixed: BTreeMap::new(),
        body_template: None,
        access: Access::Read,
        idempotent: true,
        projection: None,
        pagination: Pagination::None,
        timeout_ms: None,
        max_response_bytes: None,
        params: vec![
            Param {
                name: "id".to_owned(),
                location: ParamLocation::Path,
                ty: ParamType::String,
                required: true,
                default: None,
                fixed: None,
                enum_values: None,
                description: None,
                position: 0,
            },
            Param {
                name: "q".to_owned(),
                location: ParamLocation::Query,
                ty: ParamType::String,
                required: false,
                default: None,
                fixed: None,
                enum_values: None,
                description: None,
                position: 1,
            },
            Param {
                name: "limit".to_owned(),
                location: ParamLocation::Query,
                ty: ParamType::String,
                required: false,
                default: Some(serde_json::json!("10")),
                fixed: None,
                enum_values: None,
                description: None,
                position: 2,
            },
        ],
        description: None,
    };
    let planned = PlannedApiCall {
        url_template: UrlTemplate::parse(&call.path_template).expect("valid template"),
        origin: Origin::of(&service.base_url).expect("valid origin"),
        api_call: call.clone(),
        service: service.clone(),
        projection: None,
    };

    let _ = &service;
    // The script reaches instance `items` (its manifest), never exposed as a tool itself.
    let mut plan = EndpointPlan::for_tests(
        "ep-script",
        vec![PlannedInstance::for_tests("items", vec![planned])],
        vec![],
    );
    plan.tools.clear();
    plan.tools.push(PlannedTool {
        name: "run-script".to_owned(),
        input_schema: serde_json::json!({}),
        target: ToolTarget::Script(script_slug.clone()),
        budgets: Budgets::default(),
        gate: Default::default(),
    });
    plan.script_instances
        .insert(script_slug.clone(), BTreeSet::from([slug("items")]));
    plan
}

pub fn script_def(source: &str) -> ScriptDef {
    ScriptDef {
        access: switchyard::model::Access::Write,
        output_schema: serde_json::json!({}),
        scope: Scope::Space,
        slug: slug("demo-script"),
        source: source.to_owned(),
        params: vec![],
        instances: BTreeSet::new(),
        budgets: Budgets::default(),
        description: None,
        endpoints: Default::default(),
        commands: Default::default(),
        agents: Default::default(),
    }
}

/// Dispatches `args` to the `"item"` api_call as a **direct** caller (`caller_script = None`),
/// exposing it as a tool first since `plan_with_script` only exposes the script.
pub async fn dispatch_direct(
    mut plan: EndpointPlan,
    args: serde_json::Value,
) -> Result<serde_json::Value, DispatchError> {
    plan.tools.push(PlannedTool {
        name: "item".to_owned(),
        input_schema: serde_json::json!({}),
        target: ToolTarget::Method {
            instance: slug("items"),
            method: slug("item"),
        },
        budgets: Budgets::default(),
        gate: Default::default(),
    });
    let pool = crate::fixture::harness::loopback_pool();
    let policy = SsrfPolicy {
        allow_loopback: true,
    };
    let credentials = RunCredentials::unauthenticated();
    let ctx = DispatchContext {
        pool: &pool,
        policy: &policy,
        credentials: &credentials,
        max_redirects: 5,
    };
    let budget = CallBudget {
        max_response_bytes: 1024 * 1024,
        max_pages: 1,
        deadline: Duration::from_secs(10),
    };
    let name = CallName::Tool("item".to_owned());
    dispatch::dispatch(&plan, &ctx, None, &name, &args, budget)
        .await
        .map(|o| o.value)
}

pub async fn run(
    plan: &EndpointPlan,
    budgets: Budgets,
    caller_script: &Slug,
    script: &ScriptDef,
) -> Result<serde_json::Value, RunScriptError> {
    run_with_state(plan, budgets, caller_script, script, None).await
}

/// [`run`] with a state store behind the script (`tests/script/state_tests.rs`).
pub async fn run_with_state(
    plan: &EndpointPlan,
    budgets: Budgets,
    caller_script: &Slug,
    script: &ScriptDef,
    state: Option<StateAccess>,
) -> Result<serde_json::Value, RunScriptError> {
    let pool = crate::fixture::harness::loopback_pool();
    let policy = SsrfPolicy {
        allow_loopback: true,
    };
    let credentials = RunCredentials::unauthenticated();
    let ctx = DispatchContext {
        pool: &pool,
        policy: &policy,
        credentials: &credentials,
        max_redirects: 5,
    };
    let limits = ConcurrencyLimits::build(plan, budgets.max_concurrency);
    let meter = BudgetMeter::new(budgets);

    let host = ScriptHost {
        engine: switchyard::script::default_engine(),
        plan,
        ctx: &ctx,
        limits: &limits,
        meter: &meter,
        state,
        link: None,
    };
    run_script(&host, caller_script, script, serde_json::json!({}))
        .await
        .outcome
}
