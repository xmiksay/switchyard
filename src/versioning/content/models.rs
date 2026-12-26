//! The model conversions of [`super::Content`]'s kinds — split from `content.rs` to keep it under
//! the line cap.

use std::collections::BTreeSet;

use crate::model::{
    ApiCall, Authorization, AuthorizationKind, ClientAuth, CommandDef, DelegatedFlow, EndpointDef,
    ExternalApp, Instance, ObjectKind, Scope, ScriptDef, Service, Slug, Tag,
};
use crate::pack::convert;
use crate::pack::{PackCommand, PackEndpoint, PackScript};

use super::{
    AuthorizationContent, ContentError, ExternalAppContent, InstanceContent, ServiceContent,
    TaggedCalls, shape,
};

impl ServiceContent {
    pub fn to_models(&self, slug: &Slug) -> Result<(Service, TaggedCalls), ContentError> {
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
    /// The model without credential, expiry or revocation (those are not versioned, R2c/T7).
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
        let placement = match self.placement.as_deref() {
            None => crate::model::CredentialPlacement::Header,
            Some(p) => crate::model::CredentialPlacement::parse(p)
                .ok_or_else(|| bad(format!("unknown placement {p:?}")))?,
        };
        Ok(Authorization {
            scope: Scope::Space,
            slug: slug.clone(),
            kind,
            credential: None,
            header_name: self.header_name.clone(),
            value_template: self.value_template.clone(),
            placement,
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
            placement: (!a.placement.is_header()).then(|| a.placement.as_str().to_owned()),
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

pub fn command_to_model(slug: &Slug, c: &PackCommand) -> Result<CommandDef, ContentError> {
    Ok(convert::command_from_pack(Scope::Space, slug.clone(), c)?)
}
