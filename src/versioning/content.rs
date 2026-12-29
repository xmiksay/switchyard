//! The canonical content of a version, per kind (R2c/T2: the pack shapes, plus small structs for
//! the kinds a pack does not carry). Content never holds a secret: a credential, client secret or
//! expiry lives in the live row (or, before the first approval, beside the version) — R2c/T7.
//!
//! References are slugs; [`Content::refs`] lists them so the pins, the cascade and the change-set
//! graph can follow them.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{
    ApiCall, Authorization, EndpointDef, ExternalApp, Instance, ObjectKey, ObjectKind, ScriptDef,
    Service, Slug,
};
use crate::pack::convert::{self, ConvertError};
use crate::pack::{
    PackAliasTarget, PackApiCall, PackCommand, PackEndpoint, PackEndpointItem, PackScript,
    PackService,
};

/// A service with its api_calls, which belong to it and are approved with its version
/// (approvals.md).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServiceContent {
    #[serde(flatten)]
    pub service: PackService,
    #[serde(default)]
    pub api_calls: BTreeMap<String, PackApiCall>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalAppContent {
    pub issuer: String,
    pub client_id: String,
    /// `secret` | `federated`.
    pub client_auth: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizationContent {
    /// `delegated` | `app` | `token`.
    pub kind: String,
    #[serde(default)]
    pub flow: Option<String>,
    /// The external app of an `app` authorization.
    #[serde(default)]
    pub app: Option<String>,
    pub header_name: String,
    pub value_template: String,
    /// `path_prefix` (Rozhodnutí 5/O3); absent is `header`, so older hashes stay put.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceContent {
    pub service: String,
    #[serde(default)]
    pub authorization: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub audience: Option<String>,
    pub bound_origin: String,
}

// A version's content lives for one decode; boxing the agent (Fáze 8's session fields made it
// the largest) would only add noise to every match.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    Service(ServiceContent),
    ExternalApp(ExternalAppContent),
    Authorization(AuthorizationContent),
    Instance(InstanceContent),
    Command(PackCommand),
    Skill(crate::agent::SkillSpec),
    Agent(crate::agent::AgentSpec),
    Script(PackScript),
    Endpoint(PackEndpoint),
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum ContentError {
    #[error("{kind} content: {message}")]
    Shape { kind: ObjectKind, message: String },
    #[error(transparent)]
    Convert(#[from] ConvertError),
}

fn shape(kind: ObjectKind, message: impl Into<String>) -> ContentError {
    ContentError::Shape {
        kind,
        message: message.into(),
    }
}

impl Content {
    pub fn kind(&self) -> ObjectKind {
        match self {
            Content::Service(_) => ObjectKind::Service,
            Content::ExternalApp(_) => ObjectKind::ExternalApp,
            Content::Authorization(_) => ObjectKind::Authorization,
            Content::Instance(_) => ObjectKind::Instance,
            Content::Command(_) => ObjectKind::Command,
            Content::Skill(_) => ObjectKind::Skill,
            Content::Agent(_) => ObjectKind::Agent,
            Content::Script(_) => ObjectKind::Script,
            Content::Endpoint(_) => ObjectKind::Endpoint,
        }
    }

    pub fn parse(kind: ObjectKind, value: &Value) -> Result<Self, ContentError> {
        fn de<T: serde::de::DeserializeOwned>(
            kind: ObjectKind,
            value: &Value,
        ) -> Result<T, ContentError> {
            serde_json::from_value(value.clone()).map_err(|e| shape(kind, e.to_string()))
        }
        Ok(match kind {
            ObjectKind::Service => Content::Service(de(kind, value)?),
            ObjectKind::ExternalApp => Content::ExternalApp(de(kind, value)?),
            ObjectKind::Authorization => Content::Authorization(de(kind, value)?),
            ObjectKind::Instance => Content::Instance(de(kind, value)?),
            ObjectKind::Command => Content::Command(de(kind, value)?),
            ObjectKind::Skill => Content::Skill(de(kind, value)?),
            ObjectKind::Agent => Content::Agent(de(kind, value)?),
            ObjectKind::Script => Content::Script(de(kind, value)?),
            ObjectKind::Endpoint => Content::Endpoint(de(kind, value)?),
        })
    }

    /// The canonical JSON (keys sorted: `serde_json` without `preserve_order`).
    pub fn to_value(&self) -> Result<Value, ContentError> {
        let kind = self.kind();
        let v = match self {
            Content::Service(c) => serde_json::to_value(c),
            Content::ExternalApp(c) => serde_json::to_value(c),
            Content::Authorization(c) => serde_json::to_value(c),
            Content::Instance(c) => serde_json::to_value(c),
            Content::Command(c) => serde_json::to_value(c),
            Content::Skill(c) => serde_json::to_value(c),
            Content::Agent(c) => serde_json::to_value(c),
            Content::Script(c) => serde_json::to_value(c),
            Content::Endpoint(c) => serde_json::to_value(c),
        };
        v.map_err(|e| shape(kind, e.to_string()))
    }

    /// The objects this content references, by slug.
    pub fn refs(&self) -> BTreeSet<ObjectKey> {
        let mut out = BTreeSet::new();
        let mut add = |kind: ObjectKind, slug: &str| {
            if let Ok(slug) = slug.parse::<Slug>() {
                out.insert((kind, slug));
            }
        };
        match self {
            Content::Service(_) | Content::ExternalApp(_) => {}
            Content::Authorization(a) => {
                if let Some(app) = a.app.as_deref().filter(|_| a.kind == "app") {
                    add(ObjectKind::ExternalApp, app);
                }
            }
            Content::Instance(i) => {
                add(ObjectKind::Service, &i.service);
                if let Some(a) = &i.authorization {
                    add(ObjectKind::Authorization, a);
                }
            }
            Content::Command(c) => {
                crate::model::setup::setup_instances(&c.setup)
                    .iter()
                    .for_each(|i| add(ObjectKind::Instance, i));
            }
            Content::Skill(_) => {}
            Content::Agent(a) => {
                a.skills.iter().for_each(|s| add(ObjectKind::Skill, s));
                a.endpoints
                    .iter()
                    .for_each(|e| add(ObjectKind::Endpoint, e));
                crate::model::setup::setup_instances(&a.setup)
                    .iter()
                    .for_each(|i| add(ObjectKind::Instance, i));
            }
            Content::Script(s) => {
                s.instances
                    .iter()
                    .for_each(|i| add(ObjectKind::Instance, i));
                s.endpoints
                    .iter()
                    .for_each(|e| add(ObjectKind::Endpoint, e));
                s.commands.iter().for_each(|c| add(ObjectKind::Command, c));
                s.agents.iter().for_each(|a| add(ObjectKind::Agent, a));
            }
            Content::Endpoint(e) => {
                for item in &e.items {
                    match item {
                        PackEndpointItem::Instance(i) => add(ObjectKind::Instance, i),
                        PackEndpointItem::Script(s) => add(ObjectKind::Script, s),
                        PackEndpointItem::Endpoint(e) => add(ObjectKind::Endpoint, e),
                        PackEndpointItem::Command(c) => add(ObjectKind::Command, c),
                        PackEndpointItem::Skill(s) => add(ObjectKind::Skill, s),
                    }
                }
                for target in e.aliases.values() {
                    match target {
                        PackAliasTarget::Method { instance, .. } => {
                            add(ObjectKind::Instance, instance)
                        }
                        PackAliasTarget::Script(s) => add(ObjectKind::Script, s),
                        PackAliasTarget::EndpointTool { endpoint, .. } => {
                            add(ObjectKind::Endpoint, endpoint)
                        }
                        PackAliasTarget::Command(c) => add(ObjectKind::Command, c),
                    }
                }
            }
        }
        out
    }
}

/// Content from the model types (what the API and tests hold).
impl Content {
    pub fn service(service: &Service, calls: &[ApiCall]) -> Self {
        Content::Service(ServiceContent::from_models(service, calls))
    }

    pub fn external_app(app: &ExternalApp) -> Self {
        Content::ExternalApp(ExternalAppContent::from_model(app))
    }

    pub fn authorization(a: &Authorization) -> Self {
        Content::Authorization(AuthorizationContent::from_model(a))
    }

    /// `None` for a broken instance (no service), which no version can describe.
    pub fn instance(i: &Instance) -> Option<Self> {
        InstanceContent::from_model(i).map(Content::Instance)
    }

    pub fn script(s: &ScriptDef) -> Self {
        Content::Script(convert::script_to_pack(s))
    }

    pub fn endpoint(e: &EndpointDef) -> Self {
        Content::Endpoint(convert::endpoint_to_pack(e))
    }

    pub fn command(c: &crate::model::CommandDef) -> Self {
        Content::Command(convert::command_to_pack(c))
    }
}

/// The references of a stored content value; malformed content references nothing.
pub fn refs_of(kind: ObjectKind, value: &Value) -> BTreeSet<ObjectKey> {
    Content::parse(kind, value)
        .map(|c| c.refs())
        .unwrap_or_default()
}

mod models;

/// Whether two stored contents of a `kind` describe the same definition — the one "is it
/// unchanged" check of every surface that may skip a write (a re-save, `make seed`,
/// `import --space`, a plugin re-apply) and of the change kind a reviewer sees.
///
/// Before issue #53 an api_call's (inside its service's version) and a script's content held
/// `tags`; the content types no longer have it, so an aged approved version would differ from
/// every re-save by that field alone and churn a pending version per object. The comparison
/// ignores it; the stored content and its hash stay as they are.
pub fn same_content(kind: ObjectKind, a: &Value, b: &Value) -> bool {
    a == b
        || (matches!(kind, ObjectKind::Service | ObjectKind::Script)
            && without_tags(kind, a) == without_tags(kind, b))
}

fn without_tags(kind: ObjectKind, v: &Value) -> Value {
    let mut v = v.clone();
    let strip = |o: &mut Value| {
        if let Some(map) = o.as_object_mut() {
            map.remove("tags");
        }
    };
    match kind {
        ObjectKind::Script => strip(&mut v),
        ObjectKind::Service => {
            if let Some(calls) = v.get_mut("api_calls").and_then(Value::as_object_mut) {
                calls.values_mut().for_each(strip);
            }
        }
        _ => {}
    }
    v
}
pub use models::{command_to_model, endpoint_to_model, script_to_model};

#[cfg(test)]
#[path = "content_tests.rs"]
mod tests;
