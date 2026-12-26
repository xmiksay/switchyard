//! `model::` <-> `pack::Pack*` conversions for the admin API's DTOs (a DTO body *is* a `Pack*`
//! shape, see `dto`): `pack::convert`'s, with the error as the plain message an
//! [`crate::server::error::ApiError::BadRequest`] carries. These are HTTP input-shape problems
//! reported one at a time, not `pack::validate`'s "every failure at once" contract — that runs
//! separately (`validate_write`) once conversion has produced a well-typed value.

use std::collections::BTreeSet;

use crate::model::{ApiCall, EndpointDef, Origin, Scope, ScriptDef, Service, Slug, Tag};
use crate::pack::convert as pack;
use crate::pack::{PackApiCall, PackEndpoint, PackScript, PackService};

pub(crate) use crate::pack::convert::{
    access_to_str, api_call_to_pack, endpoint_to_pack, script_to_pack, service_to_pack,
};

fn msg(e: pack::ConvertError) -> String {
    e.to_string()
}

pub(crate) fn parse_slug(s: &str) -> Result<Slug, String> {
    pack::parse_slug(s).map_err(msg)
}

pub(crate) fn parse_url(s: &str) -> Result<url::Url, String> {
    pack::parse_url(s).map_err(msg)
}

pub(crate) fn parse_origin(s: &str) -> Result<Origin, String> {
    pack::parse_origin(s).map_err(msg)
}

pub(crate) fn tags_from_pack(tags: &BTreeSet<String>) -> Result<BTreeSet<Tag>, String> {
    pack::tags_from_pack(tags).map_err(msg)
}

pub(crate) fn service_from_pack(
    scope: Scope,
    slug: Slug,
    s: &PackService,
) -> Result<Service, String> {
    pack::service_from_pack(scope, slug, s).map_err(msg)
}

pub(crate) fn api_call_from_pack(
    scope: Scope,
    slug: Slug,
    service_slug: Slug,
    c: &PackApiCall,
) -> Result<ApiCall, String> {
    pack::api_call_from_pack(scope, slug, service_slug, c).map_err(msg)
}

pub(crate) fn script_from_pack(
    scope: Scope,
    slug: Slug,
    s: &PackScript,
) -> Result<ScriptDef, String> {
    pack::script_from_pack(scope, slug, s).map_err(msg)
}

pub(crate) fn endpoint_from_pack(
    scope: Scope,
    slug: Slug,
    e: &PackEndpoint,
) -> Result<EndpointDef, String> {
    pack::endpoint_from_pack(scope, slug, e).map_err(msg)
}
