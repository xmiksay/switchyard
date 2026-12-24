//! The canonical content of a version, per kind (T2: the pack shapes, plus small structs for
//! the kinds a pack does not carry). Content never holds a secret: a credential, client secret or
//! expiry lives in the live row (or, before the first approval, beside the version) — T7.
//!
//! References are slugs; [`Content::refs`] lists them so the pins, the cascade and the change-set
//! graph can follow them.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{
    ApiCall, Authorization, AuthorizationKind, ClientAuth, DelegatedFlow, EndpointDef, ExternalApp,
    Instance, ObjectKey, ObjectKind, Scope, ScriptDef, Service, Slug, Tag,
};
use crate::pack::convert::{self, ConvertError};
use crate::pack::{
    PackAliasTarget, PackApiCall, PackEndpoint, PackEndpointItem, PackScript, PackService,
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

#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    Service(ServiceContent),
    ExternalApp(ExternalAppContent),
    Authorization(AuthorizationContent),
    Instance(InstanceContent),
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
            Content::Script(s) => s
                .instances
                .iter()
                .for_each(|i| add(ObjectKind::Instance, i)),
            Content::Endpoint(e) => {
                for item in &e.items {
                    match item {
                        PackEndpointItem::Instance(i) => add(ObjectKind::Instance, i),
                        PackEndpointItem::Script(s) => add(ObjectKind::Script, s),
                    }
                }
                for target in e.aliases.values() {
                    match target {
                        PackAliasTarget::Method { instance, .. } => {
                            add(ObjectKind::Instance, instance)
                        }
                        PackAliasTarget::Script(s) => add(ObjectKind::Script, s),
                    }
                }
            }
        }
        out
    }
}

/// Content from the model types (what the API and tests hold).
impl Content {
    pub fn service(service: &Service, calls: &[(ApiCall, BTreeSet<Tag>)]) -> Self {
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

    pub fn script(s: &ScriptDef, tags: &BTreeSet<Tag>) -> Self {
        Content::Script(convert::script_to_pack(s, tags))
    }

    pub fn endpoint(e: &EndpointDef) -> Self {
        Content::Endpoint(convert::endpoint_to_pack(e))
    }
}

/// The references of a stored content value; malformed content references nothing.
pub fn refs_of(kind: ObjectKind, value: &Value) -> BTreeSet<ObjectKey> {
    Content::parse(kind, value)
        .map(|c| c.refs())
        .unwrap_or_default()
}

impl ServiceContent {
    pub fn to_models(
        &self,
        slug: &Slug,
    ) -> Result<(Service, Vec<(ApiCall, BTreeSet<Tag>)>), ContentError> {
        let service = convert::service_from_pack(Scope::Space, slug.clone(), &self.service)?;
        let mut calls = Vec::with_capacity(self.api_calls.len());
        for (call_slug, call) in &self.api_calls {
            let api_call = convert::api_call_from_pack(
                Scope::Space,
                convert::parse_slug(call_slug)?,
                slug.clone(),
                call,
            )?;
            calls.push((api_call, convert::tags_from_pack(&call.tags)?));
        }
        Ok((service, calls))
    }

    pub fn from_models(service: &Service, calls: &[(ApiCall, BTreeSet<Tag>)]) -> Self {
        Self {
            service: convert::service_to_pack(service),
            api_calls: calls
                .iter()
                .map(|(c, tags)| {
                    (
                        c.slug.as_str().to_owned(),
                        convert::api_call_to_pack(c, tags),
                    )
                })
                .collect(),
        }
    }
}

impl ExternalAppContent {
    pub fn to_model(&self, slug: &Slug) -> Result<ExternalApp, ContentError> {
        Ok(ExternalApp {
            scope: Scope::Space,
            slug: slug.clone(),
            issuer: convert::parse_url(&self.issuer)?,
            client_id: self.client_id.clone(),
            client_auth: match self.client_auth.as_str() {
                "secret" => ClientAuth::Secret,
                "federated" => ClientAuth::Federated,
                other => {
                    return Err(shape(
                        ObjectKind::ExternalApp,
                        format!("client_auth {other:?}"),
                    ));
                }
            },
            client_secret: None,
        })
    }

    pub fn from_model(app: &ExternalApp) -> Self {
        Self {
            issuer: app.issuer.as_str().trim_end_matches('/').to_owned(),
            client_id: app.client_id.clone(),
            client_auth: app.client_auth.as_str().to_owned(),
        }
    }
}

impl AuthorizationContent {
    /// The model without credential, expiry or revocation (those are not versioned, T7).
    pub fn to_model(&self, slug: &Slug) -> Result<Authorization, ContentError> {
        let bad = |m: String| shape(ObjectKind::Authorization, m);
        let kind = match (self.kind.as_str(), self.flow.as_deref()) {
            ("delegated", Some("obo")) => AuthorizationKind::Delegated(DelegatedFlow::Obo),
            ("delegated", Some("token_exchange")) => {
                AuthorizationKind::Delegated(DelegatedFlow::TokenExchange)
            }
            ("app", None | Some("client_credentials")) => AuthorizationKind::App {
                app: convert::parse_slug(
                    self.app
                        .as_deref()
                        .ok_or_else(|| bad("an app authorization names its app".into()))?,
                )?,
            },
            ("token", None) => AuthorizationKind::Token,
            (k, f) => return Err(bad(format!("unsupported kind/flow {k:?}/{f:?}"))),
        };
        Ok(Authorization {
            scope: Scope::Space,
            slug: slug.clone(),
            kind,
            credential: None,
            header_name: self.header_name.clone(),
            value_template: self.value_template.clone(),
            expires_at: None,
            revoked_at: None,
        })
    }

    pub fn from_model(a: &Authorization) -> Self {
        let (kind, flow, app) = match &a.kind {
            AuthorizationKind::Delegated(f) => ("delegated", Some(f.as_str()), None),
            AuthorizationKind::App { app } => (
                "app",
                Some("client_credentials"),
                Some(app.as_str().to_owned()),
            ),
            AuthorizationKind::Token => ("token", None, None),
        };
        Self {
            kind: kind.to_owned(),
            flow: flow.map(str::to_owned),
            app,
            header_name: a.header_name.clone(),
            value_template: a.value_template.clone(),
        }
    }

    /// `app` and `token` act as an application, not as the caller (approvals.md).
    pub fn is_application(&self) -> bool {
        self.kind != "delegated"
    }
}

impl InstanceContent {
    pub fn to_model(&self, slug: &Slug) -> Result<Instance, ContentError> {
        Ok(Instance {
            scope: Scope::Space,
            slug: slug.clone(),
            service_slug: Some(convert::parse_slug(&self.service)?),
            authorization: self
                .authorization
                .as_deref()
                .map(convert::parse_slug)
                .transpose()?,
            scopes: self.scopes.clone(),
            audience: self.audience.clone(),
            bound_origin: convert::parse_origin(&self.bound_origin)?,
        })
    }

    pub fn from_model(i: &Instance) -> Option<Self> {
        Some(Self {
            service: i.service_slug.as_ref()?.as_str().to_owned(),
            authorization: i.authorization.as_ref().map(|a| a.as_str().to_owned()),
            scopes: i.scopes.clone(),
            audience: i.audience.clone(),
            bound_origin: i.bound_origin.to_string(),
        })
    }
}

pub fn script_to_model(
    slug: &Slug,
    s: &PackScript,
) -> Result<(ScriptDef, BTreeSet<Tag>), ContentError> {
    Ok((
        convert::script_from_pack(Scope::Space, slug.clone(), s)?,
        convert::tags_from_pack(&s.tags)?,
    ))
}

pub fn endpoint_to_model(slug: &Slug, e: &PackEndpoint) -> Result<EndpointDef, ContentError> {
    Ok(convert::endpoint_from_pack(Scope::Space, slug.clone(), e)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn instance_refs_name_its_service_and_authorization() {
        let c = Content::parse(
            ObjectKind::Instance,
            &json!({"service": "crm", "authorization": "crm-app",
                    "bound_origin": "https://crm.example.com"}),
        )
        .unwrap();
        let refs = c.refs();
        assert!(refs.contains(&(ObjectKind::Service, "crm".parse().unwrap())));
        assert!(refs.contains(&(ObjectKind::Authorization, "crm-app".parse().unwrap())));
    }

    #[test]
    fn endpoint_refs_cover_items_and_aliases() {
        let c = Content::parse(
            ObjectKind::Endpoint,
            &json!({"items": [{"instance": "a"}, {"script": "s"}],
                    "aliases": {"x": {"method": {"instance": "b", "method": "m"}}}}),
        )
        .unwrap();
        let refs: Vec<_> = c
            .refs()
            .into_iter()
            .map(|(k, s)| (k, s.into_string()))
            .collect();
        assert_eq!(
            refs,
            vec![
                (ObjectKind::Instance, "a".into()),
                (ObjectKind::Instance, "b".into()),
                (ObjectKind::Script, "s".into())
            ]
        );
    }

    #[test]
    fn content_round_trips_through_its_canonical_json() {
        let v = json!({"kind": "token", "flow": null, "app": null,
                       "header_name": "Authorization", "value_template": "Bearer {token}"});
        let c = Content::parse(ObjectKind::Authorization, &v).unwrap();
        assert_eq!(c.to_value().unwrap(), v);
        assert!(c.refs().is_empty());
    }
}
