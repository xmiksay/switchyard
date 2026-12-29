//! `ApiCall`/`ScriptDef`/`EndpointDef` conversions — the shapes that compose the scalars in
//! [`super`], split out purely to keep that file under the workspace's 400-line cap.

use crate::model::Scope;
use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr;

use crate::model::{
    AliasTarget, ApiCall, EndpointDef, EndpointItem, Instance, ScriptDef, Slug, Tag,
};

use super::{
    ConvertError, access_from_str, access_to_str, budgets_from_pack, budgets_to_pack,
    pagination_from_pack, pagination_to_pack, param_from_pack, param_to_pack, parse_origin,
    parse_slug, projection_from_pack, projection_to_pack,
};
use crate::pack::{
    PackAliasTarget, PackApiCall, PackEndpoint, PackEndpointItem, PackInstance, PackScript,
};

pub(crate) fn api_call_to_pack(c: &ApiCall, tags: &BTreeSet<Tag>) -> PackApiCall {
    PackApiCall {
        service: c.service_slug.as_str().to_owned(),
        method: c.method.as_str().to_owned(),
        path_template: c.path_template.clone(),
        query_fixed: c.query_fixed.clone(),
        body_template: c.body_template.clone(),
        access: access_to_str(c.access).to_owned(),
        idempotent: c.idempotent,
        projection: c.projection.as_ref().map(projection_to_pack),
        pagination: pagination_to_pack(&c.pagination),
        timeout_ms: c.timeout_ms,
        max_response_bytes: c.max_response_bytes,
        params: c.params.iter().map(param_to_pack).collect(),
        tags: tags.iter().map(|t| t.0.as_str().to_owned()).collect(),
        description: c.description.clone(),
    }
}

pub(crate) fn api_call_from_pack(
    scope: Scope,
    slug: Slug,
    service_slug: Slug,
    c: &PackApiCall,
) -> Result<ApiCall, ConvertError> {
    let method = http::Method::from_str(&c.method)
        .map_err(|e| ConvertError::Method(c.method.clone(), e.to_string()))?;
    Ok(ApiCall {
        scope,
        slug,
        service_slug,
        method,
        path_template: c.path_template.clone(),
        query_fixed: c.query_fixed.clone(),
        body_template: c.body_template.clone(),
        access: access_from_str(&c.access)?,
        idempotent: c.idempotent,
        projection: c
            .projection
            .as_ref()
            .map(projection_from_pack)
            .transpose()?,
        pagination: pagination_from_pack(&c.pagination)?,
        timeout_ms: c.timeout_ms,
        max_response_bytes: c.max_response_bytes,
        params: c
            .params
            .iter()
            .map(param_from_pack)
            .collect::<Result<Vec<_>, _>>()?,
        description: c.description.clone(),
    })
}

pub(crate) fn script_to_pack(s: &ScriptDef, tags: &BTreeSet<Tag>) -> PackScript {
    PackScript {
        kind: crate::pack::SCRIPT_KIND_RUNE.to_owned(),
        source: s.source.clone(),
        params: s.params.iter().map(param_to_pack).collect(),
        instances: s.instances.iter().map(|i| i.as_str().to_owned()).collect(),
        endpoints: s.endpoints.iter().map(|e| e.as_str().to_owned()).collect(),
        commands: s.commands.iter().map(|c| c.as_str().to_owned()).collect(),
        agents: s.agents.iter().map(|c| c.as_str().to_owned()).collect(),
        budgets: budgets_to_pack(&s.budgets),
        description: s.description.clone(),
        tags: tags.iter().map(|t| t.0.as_str().to_owned()).collect(),
        v1: Default::default(),
        output_schema: s.output_schema.clone(),
        access: access_to_str(s.access).to_owned(),
    }
}

pub(crate) fn script_from_pack(
    scope: Scope,
    slug: Slug,
    s: &PackScript,
) -> Result<ScriptDef, ConvertError> {
    let instances = s
        .instances
        .iter()
        .map(|i| parse_slug(i))
        .collect::<Result<BTreeSet<_>, ConvertError>>()?;
    let endpoints = s
        .endpoints
        .iter()
        .map(|e| parse_slug(e))
        .collect::<Result<BTreeSet<_>, ConvertError>>()?;
    let commands = s
        .commands
        .iter()
        .map(|c| parse_slug(c))
        .collect::<Result<BTreeSet<_>, ConvertError>>()?;
    Ok(ScriptDef {
        scope,
        slug,
        source: s.source.clone(),
        params: s
            .params
            .iter()
            .map(param_from_pack)
            .collect::<Result<Vec<_>, _>>()?,
        instances,
        budgets: budgets_from_pack(&s.budgets),
        description: s.description.clone(),
        output_schema: s.output_schema.clone(),
        access: access_from_str(&s.access)?,
        endpoints,
        commands,
        agents: s
            .agents
            .iter()
            .map(|a| parse_slug(a))
            .collect::<Result<BTreeSet<_>, ConvertError>>()?,
    })
}

/// An instance never carries its authorization into a pack (I4, I5). `None`: it is broken (its
/// service was deleted), which no pack can express.
pub(crate) fn instance_to_pack(i: &Instance) -> Option<PackInstance> {
    Some(PackInstance {
        service: i.service_slug.as_ref()?.as_str().to_owned(),
        bound_origin: Some(i.bound_origin.to_string()),
    })
}

/// `default_origin` is the service's own origin, used when the pack names none.
pub(crate) fn instance_from_pack(
    scope: Scope,
    slug: Slug,
    i: &PackInstance,
    default_origin: &crate::model::Origin,
) -> Result<Instance, ConvertError> {
    Ok(Instance {
        scope,
        slug,
        service_slug: Some(parse_slug(&i.service)?),
        authorization: None,
        scopes: Vec::new(),
        audience: None,
        bound_origin: match &i.bound_origin {
            Some(o) => parse_origin(o)?,
            None => default_origin.clone(),
        },
    })
}

fn item_to_pack(i: &EndpointItem) -> PackEndpointItem {
    match i {
        EndpointItem::Instance(s) => PackEndpointItem::Instance(s.as_str().to_owned()),
        EndpointItem::Script(s) => PackEndpointItem::Script(s.as_str().to_owned()),
        EndpointItem::Endpoint(s) => PackEndpointItem::Endpoint(s.as_str().to_owned()),
        EndpointItem::Command(s) => PackEndpointItem::Command(s.as_str().to_owned()),
        EndpointItem::Skill(s) => PackEndpointItem::Skill(s.as_str().to_owned()),
    }
}

fn item_from_pack(i: &PackEndpointItem) -> Result<EndpointItem, ConvertError> {
    Ok(match i {
        PackEndpointItem::Instance(s) => EndpointItem::Instance(parse_slug(s)?),
        PackEndpointItem::Script(s) => EndpointItem::Script(parse_slug(s)?),
        PackEndpointItem::Endpoint(s) => EndpointItem::Endpoint(parse_slug(s)?),
        PackEndpointItem::Command(s) => EndpointItem::Command(parse_slug(s)?),
        PackEndpointItem::Skill(s) => EndpointItem::Skill(parse_slug(s)?),
    })
}

fn alias_to_pack(t: &AliasTarget) -> PackAliasTarget {
    match t {
        AliasTarget::Method { instance, method } => PackAliasTarget::Method {
            instance: instance.as_str().to_owned(),
            method: method.as_str().to_owned(),
        },
        AliasTarget::Script(s) => PackAliasTarget::Script(s.as_str().to_owned()),
        AliasTarget::EndpointTool { endpoint, tool } => PackAliasTarget::EndpointTool {
            endpoint: endpoint.as_str().to_owned(),
            tool: tool.clone(),
        },
        AliasTarget::Command(s) => PackAliasTarget::Command(s.as_str().to_owned()),
    }
}

fn alias_from_pack(t: &PackAliasTarget) -> Result<AliasTarget, ConvertError> {
    Ok(match t {
        PackAliasTarget::Method { instance, method } => AliasTarget::Method {
            instance: parse_slug(instance)?,
            method: parse_slug(method)?,
        },
        PackAliasTarget::Script(s) => AliasTarget::Script(parse_slug(s)?),
        PackAliasTarget::EndpointTool { endpoint, tool } => AliasTarget::EndpointTool {
            endpoint: parse_slug(endpoint)?,
            tool: tool.clone(),
        },
        PackAliasTarget::Command(s) => AliasTarget::Command(parse_slug(s)?),
    })
}

pub(crate) fn endpoint_to_pack(e: &EndpointDef) -> PackEndpoint {
    PackEndpoint {
        items: e.items.iter().map(item_to_pack).collect(),
        write_ceiling: access_to_str(e.write_ceiling).to_owned(),
        budgets: budgets_to_pack(&e.budgets),
        instructions: e.instructions.clone(),
        enabled: e.enabled,
        aliases: e
            .aliases
            .iter()
            .map(|(a, t)| (a.clone(), alias_to_pack(t)))
            .collect(),
        v1: Default::default(),
    }
}

pub(crate) fn endpoint_from_pack(
    scope: Scope,
    slug: Slug,
    e: &PackEndpoint,
) -> Result<EndpointDef, ConvertError> {
    let aliases = e
        .aliases
        .iter()
        .map(|(a, t)| Ok((a.clone(), alias_from_pack(t)?)))
        .collect::<Result<BTreeMap<_, _>, ConvertError>>()?;
    Ok(EndpointDef {
        scope,
        slug,
        items: e
            .items
            .iter()
            .map(item_from_pack)
            .collect::<Result<Vec<_>, _>>()?,
        write_ceiling: access_from_str(&e.write_ceiling)?,
        budgets: budgets_from_pack(&e.budgets),
        instructions: e.instructions.clone(),
        enabled: e.enabled,
        aliases,
    })
}
