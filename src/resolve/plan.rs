//! [`EndpointPlan`] — the immutable, fully-typed output of [`super::build_plan`]. Everything
//! here is already validated: templates parsed, projections compiled, auth bound, origins
//! computed, budgets folded. An executor (`runtime`) only ever reads this
//! type; it never re-derives any of it.

use crate::model::Scope;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use serde_json_path::JsonPath;

use crate::http::UrlTemplate;
use uuid::Uuid;

use crate::model::{
    Access, ApiCall, Budgets, Cardinality, DelegatedFlow, Origin, ParamType, Service, Slug,
};

/// A projection field with its JSONPath already parsed — the resolve-time compile step
/// `model::Projection`'s own doc comment defers to this crate's `project`/`resolve` layer.
#[derive(Debug, Clone)]
pub struct CompiledProjectionField {
    pub name: String,
    pub path: JsonPath,
    pub cardinality: Cardinality,
    pub coerce: Option<ParamType>,
}

/// A compiled [`crate::model::Projection`]: one [`JsonPath`] per field, in declaration order
/// (stable order) — the same order the projected output's fields are emitted in.
#[derive(Debug, Clone, Default)]
pub struct CompiledProjection {
    pub fields: Vec<CompiledProjectionField>,
}

/// A selected api_call, ready to bind and send: its own definition, the service it targets,
/// its path template already parsed (I3), its projection (if any) already compiled, and its
/// statically-derived origin (I2) — always `Origin::of(&service.base_url)`, since
/// `http::bind` never lets a param move the request off that origin (I3). Computed once,
/// here, rather than re-derived by both `origins::reachable_origins` and `instance_bind`.
#[derive(Debug, Clone)]
pub struct PlannedApiCall {
    pub api_call: ApiCall,
    pub service: Service,
    pub origin: Origin,
    pub url_template: UrlTemplate,
    pub projection: Option<CompiledProjection>,
}

/// How a planned instance authenticates — the authorization's shape without any secret. The
/// runtime turns it into a header (`credential`), minting a token if it has to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlannedAuth {
    None,
    Token {
        authorization: Slug,
        id: Uuid,
    },
    App {
        authorization: Slug,
        id: Uuid,
        app: Slug,
        app_id: Uuid,
        scopes: Vec<String>,
    },
    Delegated {
        authorization: Slug,
        id: Uuid,
        flow: DelegatedFlow,
        scopes: Vec<String>,
        audience: Option<String>,
    },
}

impl PlannedAuth {
    /// `run_calls.auth`: `none`, `token`, `app/client_credentials`, `delegated/obo`, ….
    pub fn label(&self) -> String {
        match self {
            PlannedAuth::None => "none".to_owned(),
            PlannedAuth::Token { .. } => "token".to_owned(),
            PlannedAuth::App { .. } => "app/client_credentials".to_owned(),
            PlannedAuth::Delegated { flow, .. } => format!("delegated/{}", flow.as_str()),
        }
    }

    /// The authorization's slug, unless `none`.
    pub fn authorization(&self) -> Option<&Slug> {
        match self {
            PlannedAuth::None => None,
            PlannedAuth::Token { authorization, .. }
            | PlannedAuth::App { authorization, .. }
            | PlannedAuth::Delegated { authorization, .. } => Some(authorization),
        }
    }
}

/// One instance on the plan: its service, its authorization and the methods it offers under
/// this endpoint (the service's api_calls, minus those above the write ceiling — R2d/T6).
#[derive(Debug, Clone)]
pub struct PlannedInstance {
    pub slug: Slug,
    pub scope: Scope,
    pub service: Service,
    /// I5: the instance's `bound_origin`, already checked against the service's origin.
    pub origin: Origin,
    pub auth: PlannedAuth,
    pub methods: BTreeMap<Slug, PlannedApiCall>,
}

/// What an MCP tool name resolves to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ToolTarget {
    Method {
        instance: Slug,
        method: Slug,
    },
    Script(Slug),
    /// Tool `tool` (its name there) of nested endpoint `endpoint` — run as a child run on that
    /// endpoint's plan ([`EndpointPlan::nested`]).
    Nested {
        endpoint: Slug,
        tool: String,
    },
    /// A command (Fáze 4) — [`EndpointPlan::commands`].
    Command(Slug),
    /// An agent (Fáze 7) — [`EndpointPlan::agents`]; only an agent's own package has one.
    Agent(Slug),
}

/// One row of `tools/list`: the name the agent sees, its generated `inputSchema`, what it
/// dispatches to, and the budget ceiling that applies when it runs. For a method tool that
/// ceiling is just the endpoint's own [`EndpointPlan::budgets`]; for a script tool it is
/// `Budgets::fold(endpoint.budgets, script.budgets)` (I6) — narrower, never wider.
#[derive(Debug, Clone)]
pub struct PlannedTool {
    pub name: String,
    pub input_schema: Value,
    pub target: ToolTarget,
    pub budgets: Budgets,
    /// Space endpoints whose `call` the caller must hold for this tool to exist for them: set
    /// only where a personal endpoint nests a space one (roadmap 2d, R2d/O2) — nesting inside the
    /// approved space is definer rights.
    pub gate: BTreeSet<Slug>,
}

/// What a plan was built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanKind {
    /// An endpoint: its items, ceiling, aliases and budgets.
    Endpoint,
    /// One approved script as a package of its own (roadmap Fáze 3, Rozhodnutí 3/O1): the script
    /// as its only tool, its manifest's instances and endpoints, its own budgets — and no write
    /// ceiling (the approved manifest is definer rights). What a hook or schedule runs; `slug`
    /// is the script's.
    Script,
    /// One approved command as a package of its own (Fáze 4): what a script's `command()` and a
    /// command's test run run on; `slug` is the command's.
    Command,
    /// One agent as a package of its own (Fáze 7): the agent as its only tool, the endpoints it
    /// reaches as `nested`; `slug` is the agent's.
    Agent,
}

/// The compiled, immutable plan for one endpoint. See [`super::build_plan`] for how this gets
/// built; nothing downstream may re-derive any of these fields.
#[derive(Debug, Clone)]
pub struct EndpointPlan {
    /// The endpoint's own scope; every item was resolved in it.
    pub scope: Scope,
    pub slug: Slug,
    pub kind: PlanKind,
    pub write_ceiling: Access,
    pub instructions: Option<String>,

    /// One [`PlannedTool`] per method of every listed instance and per listed script — the tool
    /// name is the method (or script) slug, or its alias.
    pub tools: Vec<PlannedTool>,

    /// Every instance the plan can call: those the endpoint lists and those its scripts'
    /// manifests name (definer rights, design §9), each with only the methods the write ceiling
    /// allows.
    pub instances: BTreeMap<Slug, PlannedInstance>,

    /// Listed or manifest instances whose service was deleted (roadmap 2b): they offer no
    /// methods, and `runtime::dispatch` answers a call to one with `service_deleted`.
    pub broken_instances: BTreeSet<Slug>,

    /// The endpoint's listed scripts, keyed by their own slug.
    pub scripts: BTreeMap<Slug, crate::model::ScriptDef>,

    /// script slug -> the instances its `api()` may name (I1's data structure: its manifest).
    /// `runtime::dispatch` resolves every script-initiated call through this and
    /// [`PlannedInstance::methods`]; anything outside them never reaches HTTP.
    pub script_instances: BTreeMap<Slug, BTreeSet<Slug>>,

    /// The statically computed reachable-origin set (I2).
    pub origins: BTreeSet<Origin>,

    /// The endpoint's own folded budget ceiling (I6).
    pub budgets: Budgets,

    /// sha256 (hex) over the canonical JSON of every definition this plan was built from.
    pub digest: String,

    /// `"<kind>:<slug>"` -> the version each space object of the plan came from (2c; empty for
    /// a personal plan). A run records it.
    pub versions: BTreeMap<String, Uuid>,

    /// `Some` for a draft run's plan: what it may do with each instance.
    pub draft: Option<super::draft::DraftPlanInfo>,

    /// Every endpoint this plan reaches — nested as items and named by its scripts' `endpoints`
    /// manifests (roadmap 2d) — planned in full, keyed by slug.
    pub nested: BTreeMap<Slug, std::sync::Arc<EndpointPlan>>,

    /// script slug -> the endpoints its `endpoint()` may name (I1, extended).
    pub script_endpoints: BTreeMap<Slug, BTreeSet<Slug>>,

    /// The commands this plan's tools run (Fáze 4), keyed by slug.
    pub commands: BTreeMap<Slug, super::command::PlannedCommand>,

    /// Every command its scripts' `commands` manifests name, each planned as a package
    /// (`PlanKind::Command`) that `command()` runs as a child run.
    pub command_plans: BTreeMap<Slug, std::sync::Arc<EndpointPlan>>,

    /// script slug -> the commands its `command()` may name (I1, extended).
    pub script_commands: BTreeMap<Slug, BTreeSet<Slug>>,

    /// The agent an agent package runs (Fáze 7), keyed by slug.
    pub agents: BTreeMap<Slug, super::agent::PlannedAgent>,

    /// Every agent its scripts' `agents` manifests name, each planned as a package
    /// (`PlanKind::Agent`) that `agent()` starts as a detached run.
    pub agent_plans: BTreeMap<Slug, std::sync::Arc<EndpointPlan>>,

    /// script slug -> the agents its `agent()` may name (I1, extended).
    pub script_agents: BTreeMap<Slug, BTreeSet<Slug>>,

    /// The skills an endpoint lists (Fáze 7): its MCP `prompts`, never tools.
    pub prompts: BTreeMap<Slug, crate::agent::SkillSpec>,
}

impl EndpointPlan {
    /// The endpoint the plan is, if it is one (`runs.endpoint_slug`).
    pub fn endpoint_slug(&self) -> Option<&Slug> {
        (self.kind == PlanKind::Endpoint).then_some(&self.slug)
    }

    pub fn tool(&self, name: &str) -> Option<&PlannedTool> {
        self.tools.iter().find(|t| t.name == name)
    }

    /// The tools `who` sees: every tool, minus those gated on a space endpoint `who` may not call
    /// (R2d/T5 — the one filter behind `tools/list`, `tools/call`, the HTTP API and OpenAPI). Who may
    /// call the endpoint at all is `authz::check`, before a plan is even resolved.
    pub fn visible_tools<'a>(
        &'a self,
        who: &'a crate::authz::Principal,
    ) -> impl Iterator<Item = &'a PlannedTool> + 'a {
        self.tools
            .iter()
            .filter(move |t| t.gate.iter().all(|e| crate::authz::owner_may_call(who, e)))
    }

    /// The tool `name`, if `who` sees it.
    pub fn visible_tool<'a>(
        &'a self,
        name: &str,
        who: &'a crate::authz::Principal,
    ) -> Option<&'a PlannedTool> {
        self.visible_tools(who).find(|t| t.name == name)
    }

    /// The planned method `method` of instance `instance`.
    pub fn method(
        &self,
        instance: &Slug,
        method: &Slug,
    ) -> Option<(&PlannedInstance, &PlannedApiCall)> {
        let planned = self.instances.get(instance)?;
        Some((planned, planned.methods.get(method)?))
    }

    /// Every planned method, across every instance.
    pub fn all_methods(&self) -> impl Iterator<Item = &PlannedApiCall> {
        self.instances.values().flat_map(|i| i.methods.values())
    }
}

impl PlannedInstance {
    /// An instance with the `none` authorization over its methods' (first) service — for tests
    /// that build a plan by hand.
    #[doc(hidden)]
    pub fn for_tests(slug: &str, methods: Vec<PlannedApiCall>) -> Self {
        let service = methods
            .first()
            .map(|m| m.service.clone())
            .expect("for_tests needs at least one method");
        let origin = Origin::of(&service.base_url).expect("test service has an origin");
        Self {
            slug: slug.parse().expect("valid test slug"),
            scope: service.scope,
            service,
            origin,
            auth: PlannedAuth::None,
            methods: methods
                .into_iter()
                .map(|m| (m.api_call.slug.clone(), m))
                .collect(),
        }
    }
}

impl EndpointPlan {
    /// A plan exposing every method of `instances` as a tool named after the method, plus
    /// `scripts` (each with its manifest) — for tests that build a plan by hand.
    #[doc(hidden)]
    pub fn for_tests(
        slug: &str,
        instances: Vec<PlannedInstance>,
        scripts: Vec<crate::model::ScriptDef>,
    ) -> Self {
        let mut tools = Vec::new();
        for i in &instances {
            for (method, call) in &i.methods {
                tools.push(PlannedTool {
                    name: method.as_str().to_owned(),
                    input_schema: crate::schema::input_schema(&call.api_call.params),
                    target: ToolTarget::Method {
                        instance: i.slug.clone(),
                        method: method.clone(),
                    },
                    budgets: Budgets::default(),
                    gate: Default::default(),
                });
            }
        }
        for s in &scripts {
            tools.push(PlannedTool {
                name: s.slug.as_str().to_owned(),
                input_schema: crate::schema::input_schema(&s.params),
                target: ToolTarget::Script(s.slug.clone()),
                budgets: Budgets::fold(Budgets::default(), s.budgets),
                gate: Default::default(),
            });
        }
        let origins = instances
            .iter()
            .flat_map(|i| i.methods.values().map(|m| m.origin.clone()))
            .collect();
        Self {
            scope: Scope::Space,
            slug: slug.parse().expect("valid test slug"),
            kind: PlanKind::Endpoint,
            write_ceiling: Access::Write,
            instructions: None,
            tools,
            script_instances: scripts
                .iter()
                .map(|s| (s.slug.clone(), s.instances.clone()))
                .collect(),
            scripts: scripts.into_iter().map(|s| (s.slug.clone(), s)).collect(),
            instances: instances.into_iter().map(|i| (i.slug.clone(), i)).collect(),
            broken_instances: BTreeSet::new(),
            origins,
            budgets: Budgets::default(),
            digest: "test".to_owned(),
            versions: BTreeMap::new(),
            draft: None,
            nested: BTreeMap::new(),
            script_endpoints: BTreeMap::new(),
            commands: BTreeMap::new(),
            command_plans: BTreeMap::new(),
            script_commands: BTreeMap::new(),
            agents: Default::default(),
            agent_plans: Default::default(),
            script_agents: Default::default(),
            prompts: Default::default(),
        }
    }
}
