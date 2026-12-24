//! `ApiCall`/`ScriptDef`/`EndpointDef` conversions — the shapes that compose the scalars in
//! [`super::convert`], split out purely to keep that file under the workspace's 400-line cap. See
//! that module's doc for why this mirrors `pack::convert::items` rather than calling it.

use crate::model::Scope;
use std::collections::BTreeSet;
use std::str::FromStr;

use crate::model::{ApiCall, EndpointDef, ScriptDef, Slug, Tag};
use crate::pack::{PackApiCall, PackEndpoint, PackScript};

use super::convert::{
    access_from_str, access_to_str, pagination_from_pack, pagination_to_pack, param_from_pack,
    param_to_pack, projection_from_pack, projection_to_pack,
};

pub fn api_call_to_pack(c: &ApiCall, tags: &BTreeSet<Tag>) -> PackApiCall {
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
        tags: super::convert::tags_to_pack(tags),
        description: c.description.clone(),
    }
}

pub fn api_call_from_pack(
    scope: Scope,
    slug: Slug,
    service_slug: Slug,
    c: &PackApiCall,
) -> Result<ApiCall, String> {
    let method = http::Method::from_str(&c.method)
        .map_err(|e| format!("http method {:?}: {e}", c.method))?;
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

// Scripts, endpoints and instances share `pack::convert`'s conversions outright; only the error
// type differs (a plain message here).

pub fn script_to_pack(s: &ScriptDef, tags: &BTreeSet<Tag>) -> PackScript {
    crate::pack::convert::script_to_pack(s, tags)
}

pub fn script_from_pack(scope: Scope, slug: Slug, s: &PackScript) -> Result<ScriptDef, String> {
    crate::pack::convert::script_from_pack(scope, slug, s).map_err(|e| e.to_string())
}

pub fn endpoint_to_pack(e: &EndpointDef) -> PackEndpoint {
    crate::pack::convert::endpoint_to_pack(e)
}

pub fn endpoint_from_pack(
    scope: Scope,
    slug: Slug,
    e: &PackEndpoint,
) -> Result<EndpointDef, String> {
    crate::pack::convert::endpoint_from_pack(scope, slug, e).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::{PackPagination, PackParamLocation};
    use std::collections::BTreeMap as Map;
    use uuid::Uuid;

    #[test]
    fn api_call_round_trips_through_pack_shape() {
        let scope = Scope::User(Uuid::new_v4());
        let call = ApiCall {
            scope,
            slug: "call-a".parse().unwrap(),
            service_slug: "svc".parse().unwrap(),
            method: http::Method::GET,
            path_template: "/things/{id}".to_owned(),
            query_fixed: Map::new(),
            body_template: None,
            access: crate::model::Access::Read,
            idempotent: true,
            projection: None,
            pagination: crate::model::Pagination::None,
            timeout_ms: None,
            max_response_bytes: None,
            params: vec![crate::model::Param {
                name: "id".to_owned(),
                location: crate::model::ParamLocation::Path,
                ty: crate::model::ParamType::String,
                required: true,
                default: None,
                fixed: None,
                enum_values: None,
                description: None,
                position: 0,
            }],
            description: Some("fetch a thing".to_owned()),
        };
        let tags = BTreeSet::from([Tag("demo".parse().unwrap())]);
        let pack = api_call_to_pack(&call, &tags);
        assert!(matches!(pack.pagination, PackPagination::None));
        assert!(matches!(pack.params[0].location, PackParamLocation::Path));
        let back =
            api_call_from_pack(scope, call.slug.clone(), call.service_slug.clone(), &pack).unwrap();
        assert_eq!(back, call);
    }

    #[test]
    fn endpoint_round_trips_through_pack_shape() {
        let scope = Scope::User(Uuid::new_v4());
        let endpoint = EndpointDef {
            scope,
            slug: "ep".parse().unwrap(),
            items: vec![
                crate::model::EndpointItem::Instance("crm".parse().unwrap()),
                crate::model::EndpointItem::Script("s".parse().unwrap()),
            ],
            write_ceiling: crate::model::Access::Read,
            budgets: crate::model::Budgets::default(),
            instructions: Some("hi".to_owned()),
            enabled: true,
            aliases: Map::from([(
                "renamed".to_owned(),
                crate::model::AliasTarget::Method {
                    instance: "crm".parse().unwrap(),
                    method: "call-a".parse().unwrap(),
                },
            )]),
        };
        let pack = endpoint_to_pack(&endpoint);
        let back = endpoint_from_pack(scope, endpoint.slug.clone(), &pack).unwrap();
        assert_eq!(back, endpoint);
    }
}
