//! The canonical "pack slice" of a plan (roadmap Fáze H): the definitions a plan was built from,
//! in their pack shapes (`pack::convert`), keyed by slug, plus each instance's service, origin
//! and the *shape* of its authorization — never a secret (I4). `resolve::digest` hashes it and
//! `runtime::snapshot` records the part one tool ran from, so the two can never drift apart.
//!
//! Every collection here is a `BTreeMap` or a pack type of them, and `serde_json` never runs with
//! `preserve_order`, so `serde_json::to_vec` of a slice is byte-stable across runs.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::Serialize;
use serde_json::{Value, json};

use crate::model::{ApiCall, Budgets, ScriptDef, Service, Slug};
use crate::pack::convert;
use crate::store::sha256_hex;

use super::EndpointPlan;
use super::agent::PlannedAgent;
use super::command::PlannedCommand;
use super::plan::{PlannedAuth, PlannedInstance};

/// sha256 (hex) of a slice's canonical JSON.
pub(crate) fn sha(slice: &Value) -> String {
    sha256_hex(&serde_json::to_vec(slice).unwrap_or_default())
}

fn value(v: impl Serialize) -> Value {
    // Only a map with non-string keys fails; no pack type has one.
    serde_json::to_value(v).unwrap_or(Value::Null)
}

/// A pack value with its slug folded in (a pack keys definitions by slug instead).
fn keyed(slug: &Slug, v: impl Serialize) -> Value {
    let mut v = value(v);
    if let Some(o) = v.as_object_mut() {
        o.insert("slug".into(), json!(slug.as_str()));
    }
    v
}

pub(crate) fn budgets(b: &Budgets) -> Value {
    value(convert::budgets_to_pack(b))
}

pub(crate) fn api_call(c: &ApiCall) -> Value {
    keyed(&c.slug, convert::api_call_to_pack(c, &BTreeSet::new()))
}

pub(crate) fn service(s: &Service) -> Value {
    keyed(&s.slug, convert::service_to_pack(s))
}

pub(crate) fn script(s: &ScriptDef) -> Value {
    keyed(&s.slug, convert::script_to_pack(s, &BTreeSet::new()))
}

/// The authorization's shape: its kind, slug and parameters — never a credential.
fn auth(a: &PlannedAuth) -> Value {
    match a {
        PlannedAuth::None => json!({"kind": "none"}),
        PlannedAuth::Token { authorization, .. } => {
            json!({"kind": "token", "authorization": authorization.as_str()})
        }
        PlannedAuth::App {
            authorization,
            app,
            scopes,
            ..
        } => json!({"kind": "app", "authorization": authorization.as_str(),
                    "app": app.as_str(), "scopes": scopes}),
        PlannedAuth::Delegated {
            authorization,
            flow,
            scopes,
            audience,
            ..
        } => json!({"kind": "delegated", "authorization": authorization.as_str(),
                    "flow": flow.as_str(), "scopes": scopes, "audience": audience}),
    }
}

/// An instance: its service, origin, authorization shape and methods.
pub(crate) fn instance(i: &PlannedInstance) -> Value {
    json!({
        "slug": i.slug.as_str(),
        "service": service(&i.service),
        "origin": i.origin.to_string(),
        "auth": auth(&i.auth),
        "methods": i.methods
            .iter()
            .map(|(m, p)| (m.as_str().to_owned(), api_call(&p.api_call)))
            .collect::<BTreeMap<_, _>>(),
    })
}

fn instances(map: &BTreeMap<String, PlannedInstance>) -> Value {
    map.iter()
        .map(|(name, i)| (name.clone(), instance(i)))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// A command with the instances its `env_from` and `setup` name.
pub(crate) fn command(c: &PlannedCommand) -> Value {
    json!({
        "def": value(convert::command_to_pack(&c.def)),
        "env_from": instances(&c.env_from),
        "setup": instances(&c.setup),
    })
}

/// An agent with its skills and setup instances.
pub(crate) fn agent(a: &PlannedAgent) -> Value {
    json!({
        "spec": value(&a.def.spec),
        "skills": value(&a.skills),
        "setup": instances(&a.setup),
    })
}

/// The digests of the plans a plan reaches, by slug.
pub(crate) fn digests(plans: &BTreeMap<Slug, Arc<EndpointPlan>>) -> Value {
    plans
        .iter()
        .map(|(s, p)| (s.as_str().to_owned(), json!(p.digest)))
        .collect::<serde_json::Map<_, _>>()
        .into()
}
