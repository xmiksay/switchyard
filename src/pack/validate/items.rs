//! api_call/script/endpoint checks — split out of [`super`] purely to keep that file under the
//! workspace's 400-line cap. Every `pub(super)` function here pushes onto the caller's
//! `Vec<ValidationError>` rather than returning early, so [`super::validate`] keeps collecting
//! every failure across every item.

use std::collections::BTreeSet;

use serde_json_path::JsonPath;

use crate::http::UrlTemplate;
use crate::model::is_header_param_name_allowed;

use super::ValidationError;
use crate::pack::{
    Pack, PackAliasTarget, PackApiCall, PackEndpoint, PackEndpointItem, PackPagination,
    PackParamLocation, PackScript,
};

/// A declared access that is neither `read` nor `write`.
pub(super) fn access_error(access: &str) -> Option<String> {
    (access != "read" && access != "write")
        .then(|| format!("access {access:?}: expected \"read\" or \"write\""))
}

pub(super) fn validate_api_call(
    errors: &mut Vec<ValidationError>,
    pack: &Pack,
    slug: &str,
    call: &PackApiCall,
) {
    let push = |errors: &mut Vec<ValidationError>, message: String| {
        errors.push(ValidationError::ApiCall {
            slug: slug.to_owned(),
            message,
        });
    };

    if !pack.services.contains_key(&call.service) {
        push(
            errors,
            format!(
                "references service {:?}, which is not in this pack",
                call.service
            ),
        );
    }
    if http::Method::from_bytes(call.method.as_bytes()).is_err() {
        push(
            errors,
            format!("method {:?} is not a valid HTTP method", call.method),
        );
    }
    if let Some(message) = access_error(&call.access) {
        push(errors, message);
    }

    match UrlTemplate::parse(&call.path_template) {
        Ok(template) => validate_path_params(errors, slug, &template, call),
        Err(e) => push(
            errors,
            format!("path_template {:?}: {e}", call.path_template),
        ),
    }

    if let Some(projection) = &call.projection {
        for field in &projection.fields {
            if let Err(e) = JsonPath::parse(&field.path) {
                push(
                    errors,
                    format!(
                        "projection field {:?} path {:?}: {e}",
                        field.name, field.path
                    ),
                );
            }
        }
    }

    if let PackPagination::Cursor {
        next_cursor_path, ..
    } = &call.pagination
        && next_cursor_path.parse::<jsonptr::PointerBuf>().is_err()
    {
        push(
            errors,
            format!("pagination next_cursor_path {next_cursor_path:?} is not a valid JSON pointer"),
        );
    }

    for p in &call.params {
        if p.fixed.is_some() && p.required {
            push(
                errors,
                format!("param {:?} is both fixed and required", p.name),
            );
        }
        // Publish-time half of `model::HEADER_PARAM_ALLOWLIST` (I3): everything else in this
        // system validates at publish time precisely so a definition cannot be saved broken —
        // `http::bind`'s own check at dispatch time stays as defence in depth, not the only gate.
        if p.location == PackParamLocation::Header && !is_header_param_name_allowed(&p.name) {
            push(
                errors,
                format!(
                    "param {:?} uses location: header with a name not in the allowlist ({:?}); \
                     allowed names are {:?}",
                    p.name,
                    p.name,
                    crate::model::HEADER_PARAM_ALLOWLIST
                ),
            );
        }
    }
}

/// I3's other half, checked here too (not just at resolve time): a path template's placeholders
/// must correspond exactly to the api_call's `location = path` params.
fn validate_path_params(
    errors: &mut Vec<ValidationError>,
    slug: &str,
    template: &UrlTemplate,
    call: &PackApiCall,
) {
    let placeholders: BTreeSet<&str> = template
        .segments()
        .iter()
        .filter_map(|s| match s {
            crate::http::Segment::Placeholder(name) => Some(name.as_str()),
            crate::http::Segment::Literal(_) => None,
        })
        .collect();
    let path_params: BTreeSet<&str> = call
        .params
        .iter()
        .filter(|p| p.location == crate::pack::PackParamLocation::Path)
        .map(|p| p.name.as_str())
        .collect();
    if placeholders != path_params {
        errors.push(ValidationError::ApiCall {
            slug: slug.to_owned(),
            message: format!(
                "path template placeholders {placeholders:?} do not match its `location: path` params {path_params:?}"
            ),
        });
    }
}

pub(super) fn validate_script(
    errors: &mut Vec<ValidationError>,
    pack: &Pack,
    slug: &str,
    script: &PackScript,
) {
    if script.kind != crate::pack::SCRIPT_KIND_RUNE {
        errors.push(ValidationError::Script {
            slug: slug.to_owned(),
            message: format!("kind {:?} is not supported (only \"rune\")", script.kind),
        });
    }
    if let Err(message) = crate::schema::output::check(&script.output_schema) {
        errors.push(ValidationError::Script {
            slug: slug.to_owned(),
            message,
        });
    }
    if let Some(message) = access_error(&script.access) {
        errors.push(ValidationError::Script {
            slug: slug.to_owned(),
            message,
        });
    }
    // An agent is always a write (issue #52): a script declared `read` cannot start one.
    if script.access == "read" && !script.agents.is_empty() {
        errors.push(ValidationError::Script {
            slug: slug.to_owned(),
            message: "is declared \"read\" but names agents; an agent is always a write".to_owned(),
        });
    }
    // Nor a command declared `write` (a missing one is reported where `commands` is checked).
    if script.access == "read" {
        for (command, def) in script
            .commands
            .iter()
            .filter_map(|c| pack.commands.get(c).map(|d| (c, d)))
        {
            if def.access != "read" {
                errors.push(ValidationError::Script {
                    slug: slug.to_owned(),
                    message: format!(
                        "is declared \"read\" but its commands names {command:?}, declared {:?}",
                        def.access
                    ),
                });
            }
        }
    }
    if script.v1.callable.is_some() {
        errors.push(ValidationError::Script {
            slug: slug.to_owned(),
            message: "`callable` is pack format 1; name instances in `instances` and call \
                      api(instance, method, args)"
                .to_owned(),
        });
    }
    for instance in &script.instances {
        if !pack.instances.contains_key(instance) {
            errors.push(ValidationError::Script {
                slug: slug.to_owned(),
                message: format!("instances names {instance:?}, which is not in this pack"),
            });
        }
    }
    for agent in &script.agents {
        if !pack.agents.contains_key(agent) {
            errors.push(ValidationError::Script {
                slug: slug.to_owned(),
                message: format!("agents names {agent:?}, which is not in this pack"),
            });
        }
    }
    for command in &script.commands {
        if !pack.commands.contains_key(command) {
            errors.push(ValidationError::Script {
                slug: slug.to_owned(),
                message: format!("commands names {command:?}, which is not in this pack"),
            });
        }
    }
    for p in &script.params {
        if p.location != crate::pack::PackParamLocation::Local {
            errors.push(ValidationError::Script {
                slug: slug.to_owned(),
                message: format!("param {:?} must use location: local", p.name),
            });
        }
    }
}

pub(super) fn validate_endpoint(
    errors: &mut Vec<ValidationError>,
    pack: &Pack,
    slug: &str,
    endpoint: &PackEndpoint,
) {
    for (key, present) in [
        ("tag_expr", endpoint.v1.tag_expr.is_some()),
        ("auth_providers", endpoint.v1.auth_providers.is_some()),
    ] {
        if present {
            errors.push(ValidationError::Endpoint {
                slug: slug.to_owned(),
                message: format!("`{key}` is pack format 1; list the endpoint's `items`"),
            });
        }
    }
    for item in &endpoint.items {
        // One ceiling rule (issue #52): an item declared above the ceiling is not allowed here.
        let declared = match item {
            PackEndpointItem::Script(s) => pack.scripts.get(s).map(|d| ("script", s, &d.access)),
            PackEndpointItem::Command(c) => pack.commands.get(c).map(|d| ("command", c, &d.access)),
            _ => None,
        };
        if let Some((kind, item, access)) = declared
            && endpoint.write_ceiling == "read"
            && access != "read"
        {
            errors.push(ValidationError::Endpoint {
                slug: slug.to_owned(),
                message: format!(
                    "{kind} {item:?} is declared {access:?}, above this endpoint's write_ceiling \"read\""
                ),
            });
        }
        let missing = match item {
            PackEndpointItem::Instance(s) => !pack.instances.contains_key(s),
            PackEndpointItem::Script(s) => !pack.scripts.contains_key(s),
            // A nested endpoint outside the pack is a space one a personal endpoint reaches; it
            // has to exist where the pack is imported, which the import checks.
            PackEndpointItem::Endpoint(s) => s == slug,
            PackEndpointItem::Command(c) => !pack.commands.contains_key(c),
            PackEndpointItem::Skill(s) => !pack.skills.contains_key(s),
        };
        if missing {
            errors.push(ValidationError::Endpoint {
                slug: slug.to_owned(),
                message: format!("item {item:?} is not in this pack"),
            });
        }
    }
    if endpoint.write_ceiling != "read" && endpoint.write_ceiling != "write" {
        errors.push(ValidationError::Endpoint {
            slug: slug.to_owned(),
            message: format!(
                "write_ceiling {:?}: expected \"read\" or \"write\"",
                endpoint.write_ceiling
            ),
        });
    }
    for target in endpoint.aliases.values() {
        let missing = match target {
            PackAliasTarget::Method { instance, method } => {
                let service = pack.instances.get(instance).map(|i| &i.service);
                !pack
                    .api_calls
                    .get(method)
                    .is_some_and(|c| Some(&c.service) == service)
            }
            PackAliasTarget::Script(s) => !pack.scripts.contains_key(s),
            PackAliasTarget::Command(c) => !endpoint
                .items
                .contains(&PackEndpointItem::Command(c.clone())),
            PackAliasTarget::EndpointTool { endpoint: e, .. } => !endpoint
                .items
                .contains(&PackEndpointItem::Endpoint(e.clone())),
        };
        if missing {
            errors.push(ValidationError::Endpoint {
                slug: slug.to_owned(),
                message: format!("alias target {target:?} is not in this pack"),
            });
        }
    }
}

/// An instance's service must travel with it.
pub(super) fn validate_instance(
    errors: &mut Vec<ValidationError>,
    pack: &Pack,
    slug: &str,
    instance: &crate::pack::PackInstance,
) {
    if !pack.services.contains_key(&instance.service) {
        errors.push(ValidationError::Instance {
            slug: slug.to_owned(),
            message: format!(
                "references service {:?}, which is not in this pack",
                instance.service
            ),
        });
    }
    if let Some(origin) = &instance.bound_origin
        && origin.parse::<crate::model::Origin>().is_err()
    {
        errors.push(ValidationError::Instance {
            slug: slug.to_owned(),
            message: format!("bound_origin {origin:?} is not an origin"),
        });
    }
}

#[cfg(test)]
#[path = "items_tests.rs"]
mod tests;
