//! The pre-import gate, run **before any transaction opens** — this module never touches a
//! database. Every check here is over the [`Pack`] value alone: slugs unique and well-formed,
//! URL templates compile, projections compile, and every instance, script and method an
//! endpoint or a script manifest names exists in the pack. [`validate`] reports **every** failure it finds, not just
//! the first — someone fixing a hand-written pack should not have to fix one error, re-run, and
//! repeat.
//!
//! A pack carries no authorization (see `pack`'s own module doc); an instance's `bound_origin`
//! is checked against its service at plan-build time (`resolve::instance_bind`, I5).
//!
//! Split into this file (version, slugs, services, the tag vocabulary) and [`items`] (api_calls,
//! scripts, endpoints — the shapes that reference the former) to keep both under the workspace's
//! 400-line cap.

mod agent;
mod command;
mod items;

#[cfg(test)]
mod cycle_tests;

use std::collections::BTreeSet;

use super::convert;
use super::validate_credentials;
use super::{Pack, PackService};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ValidationError {
    #[error("unsupported pack version {found} (this build writes and accepts only {expected})")]
    UnsupportedVersion { found: u32, expected: u32 },
    #[error("{location}: {message}")]
    Slug { location: String, message: String },
    #[error("services.{slug}: {message}")]
    Service { slug: String, message: String },
    #[error("api_calls.{slug}: {message}")]
    ApiCall { slug: String, message: String },
    #[error("instances.{slug}: {message}")]
    Instance { slug: String, message: String },
    #[error("scripts.{slug}: {message}")]
    Script { slug: String, message: String },
    #[error("commands.{slug}: {message}")]
    Command { slug: String, message: String },
    #[error("skills.{slug}: {message}")]
    Skill { slug: String, message: String },
    #[error("agents.{slug}: {message}")]
    Agent { slug: String, message: String },
    #[error("endpoints.{slug}: {message}")]
    Endpoint { slug: String, message: String },
    #[error("tags: {0}")]
    Tags(String),
    #[error("{location}.{field} looks like it contains a credential value, not a reference to one")]
    Credential { location: String, field: String },
}

/// Validates `pack` in isolation, collecting every failure it can find rather than stopping at
/// the first. `Ok(())` means `pack` is fit to hand to [`super::import::import`].
pub fn validate(pack: &Pack) -> Result<(), Vec<ValidationError>> {
    let mut errors = Vec::new();

    if pack.version != super::PACK_VERSION {
        errors.push(ValidationError::UnsupportedVersion {
            found: pack.version,
            expected: super::PACK_VERSION,
        });
    }

    for (slug, svc) in &pack.services {
        check_slug(&mut errors, "services", slug);
        validate_service(&mut errors, slug, svc);
    }
    for (slug, call) in &pack.api_calls {
        check_slug(&mut errors, "api_calls", slug);
        items::validate_api_call(&mut errors, pack, slug, call);
    }
    for (slug, instance) in &pack.instances {
        check_slug(&mut errors, "instances", slug);
        items::validate_instance(&mut errors, pack, slug, instance);
    }
    for (slug, command) in &pack.commands {
        check_slug(&mut errors, "commands", slug);
        command::validate_command(&mut errors, pack, slug, command);
    }
    for (slug, skill) in &pack.skills {
        check_slug(&mut errors, "skills", slug);
        agent::validate_skill(&mut errors, slug, skill);
    }
    for (slug, a) in &pack.agents {
        check_slug(&mut errors, "agents", slug);
        agent::validate_agent(&mut errors, pack, slug, a);
    }
    for (slug, script) in &pack.scripts {
        check_slug(&mut errors, "scripts", slug);
        items::validate_script(&mut errors, pack, slug, script);
    }
    check_cycles(&mut errors, pack);
    for (slug, endpoint) in &pack.endpoints {
        check_slug(&mut errors, "endpoints", slug);
        if RESERVED_ENDPOINT_SLUGS.contains(&slug.as_str()) {
            errors.push(ValidationError::Endpoint {
                slug: slug.clone(),
                message: "is reserved (it names a path under /api/v1)".to_owned(),
            });
        }
        items::validate_endpoint(&mut errors, pack, slug, endpoint);
    }

    validate_tag_vocabulary(&mut errors, pack);
    validate_credentials::scan(pack, &mut errors);

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Endpoint slugs that would collide with `/api/v1/{agents,runs,openapi}` (design §2). The
/// database refuses them too (`ck_endpoints_reserved_slug`).
pub const RESERVED_ENDPOINT_SLUGS: [&str; 3] = ["agents", "runs", "openapi"];

fn check_slug(errors: &mut Vec<ValidationError>, category: &'static str, slug: &str) {
    if let Err(e) = convert::parse_slug(slug) {
        errors.push(ValidationError::Slug {
            location: format!("{category}.{slug}"),
            message: e.to_string(),
        });
    }
}

fn validate_service(errors: &mut Vec<ValidationError>, slug: &str, svc: &PackService) {
    let base_url = match url::Url::parse(&svc.base_url) {
        Ok(u) => Some(u),
        Err(e) => {
            errors.push(ValidationError::Service {
                slug: slug.to_owned(),
                message: format!("base_url {:?}: {e}", svc.base_url),
            });
            None
        }
    };
    for o in &svc.origin_allowlist {
        if o.parse::<crate::model::Origin>().is_err() {
            errors.push(ValidationError::Service {
                slug: slug.to_owned(),
                message: format!("origin_allowlist entry {o:?} is not a valid origin"),
            });
        }
    }
    // `http::bind` prepends base_url's path to every api_call but never inherits its query or
    // fragment, so accepting one here would only store something that silently has no effect.
    if let Some(base_url) = &base_url
        && (base_url.query().is_some() || base_url.fragment().is_some())
    {
        errors.push(ValidationError::Service {
            slug: slug.to_owned(),
            message: "base_url must not carry a query string or fragment; put fixed query \
                      parameters in each api_call's query_fixed"
                .to_owned(),
        });
    }
    // Design correction #7: a service's own origin must be a member of its allowlist, or the
    // allowlist is trivially inconsistent with what it's supposed to bound. Compared as parsed
    // `Origin`s, not raw strings — "https://x" and "https://x:443" name the same origin.
    if let Some(base_url) = base_url
        && let Ok(origin) = crate::model::Origin::of(&base_url)
        && !contains_origin(&svc.origin_allowlist, &origin)
    {
        errors.push(ValidationError::Service {
            slug: slug.to_owned(),
            message: format!("base_url's own origin {origin} is not in origin_allowlist"),
        });
    }
}

pub(super) fn contains_origin(allowlist: &BTreeSet<String>, origin: &crate::model::Origin) -> bool {
    allowlist.iter().any(|o| {
        o.parse::<crate::model::Origin>()
            .is_ok_and(|p| &p == origin)
    })
}

fn validate_tag_vocabulary(errors: &mut Vec<ValidationError>, pack: &Pack) {
    let mut union: BTreeSet<&String> = BTreeSet::new();
    for call in pack.api_calls.values() {
        union.extend(call.tags.iter());
    }
    for script in pack.scripts.values() {
        union.extend(script.tags.iter());
    }
    let declared: BTreeSet<&String> = pack.tags.iter().collect();
    if union != declared {
        let missing: Vec<&&String> = union.difference(&declared).collect();
        let extra: Vec<&&String> = declared.difference(&union).collect();
        errors.push(ValidationError::Tags(format!(
            "declared `tags` does not equal the union of every item's own tags (missing: {missing:?}, extra: {extra:?})"
        )));
    }
}

/// A pack's scripts and endpoints (`script:<slug>` / `endpoint:<slug>`), each after the ones it
/// references — the order import writes them in. `Err` names a cycle.
pub(crate) fn definition_order(pack: &Pack) -> Result<Vec<String>, Vec<String>> {
    use std::collections::BTreeMap;
    let ep = |s: &str| format!("endpoint:{s}");
    let sc = |s: &str| format!("script:{s}");
    let mut edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (slug, script) in &pack.scripts {
        edges
            .entry(sc(slug))
            .or_default()
            .extend(script.endpoints.iter().map(|e| ep(e)));
    }
    for (slug, endpoint) in &pack.endpoints {
        let out = edges.entry(ep(slug)).or_default();
        for item in &endpoint.items {
            match item {
                super::PackEndpointItem::Endpoint(e) => out.insert(ep(e)),
                super::PackEndpointItem::Script(s) => out.insert(sc(s)),
                super::PackEndpointItem::Instance(_)
                | super::PackEndpointItem::Command(_)
                | super::PackEndpointItem::Skill(_) => false,
            };
        }
    }
    // Scripts first, then endpoints, each by slug: the order import used before 2d.
    let nodes: Vec<String> = edges.keys().cloned().collect::<Vec<_>>();
    let (mut nodes, endpoints): (Vec<String>, Vec<String>) =
        nodes.into_iter().partition(|n| n.starts_with("script:"));
    nodes.extend(endpoints);
    crate::model::graph::dependency_order(&nodes, &edges)
}

/// Endpoints nest endpoints and scripts call them (roadmap 2d): no reference may lead back.
fn check_cycles(errors: &mut Vec<ValidationError>, pack: &Pack) {
    if let Err(cycle) = definition_order(pack) {
        errors.push(ValidationError::Endpoint {
            slug: cycle
                .first()
                .map(|n| n.split_once(':').map_or(n.as_str(), |(_, s)| s).to_owned())
                .unwrap_or_default(),
            message: format!("references form a cycle: {}", cycle.join(" → ")),
        });
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    pub(super) fn service() -> PackService {
        PackService {
            base_url: "https://svc.example.com/".to_owned(),
            origin_allowlist: BTreeSet::from(["https://svc.example.com".to_owned()]),
            default_headers: BTreeMap::new(),
            timeout_ms: 5_000,
            max_concurrency: 4,
            rate_limit_per_min: None,
            max_response_bytes: 1_000_000,
        }
    }

    pub(super) fn empty_pack() -> Pack {
        Pack {
            version: super::super::PACK_VERSION,
            services: BTreeMap::new(),
            api_calls: BTreeMap::new(),
            instances: BTreeMap::new(),
            scripts: BTreeMap::new(),
            commands: BTreeMap::new(),
            skills: Default::default(),
            agents: Default::default(),
            endpoints: BTreeMap::new(),
            tags: BTreeSet::new(),
        }
    }

    #[test]
    fn reserved_endpoint_slugs_are_rejected() {
        for reserved in RESERVED_ENDPOINT_SLUGS {
            let mut pack = empty_pack();
            pack.endpoints.insert(
                reserved.to_owned(),
                crate::pack::PackEndpoint {
                    items: Vec::new(),
                    write_ceiling: "read".into(),
                    budgets: Default::default(),
                    instructions: None,
                    enabled: true,
                    aliases: Default::default(),
                    v1: Default::default(),
                },
            );
            let errors = validate(&pack).unwrap_err();
            assert!(
                errors.iter().any(|e| e.to_string().contains("reserved")),
                "{reserved}: {errors:?}"
            );
        }
    }

    #[test]
    fn empty_pack_is_valid() {
        assert!(validate(&empty_pack()).is_ok());
    }

    #[test]
    fn base_url_with_a_path_is_accepted() {
        let mut pack = empty_pack();
        let mut svc = service();
        svc.base_url = "https://svc.example.com/api/v1".to_owned();
        pack.services.insert("svc".to_owned(), svc);
        assert!(validate(&pack).is_ok());
    }

    #[test]
    fn base_url_with_a_query_or_fragment_is_rejected() {
        for base_url in [
            "https://svc.example.com/api?key=1",
            "https://svc.example.com/api?",
            "https://svc.example.com/api#top",
        ] {
            let mut pack = empty_pack();
            let mut svc = service();
            svc.base_url = base_url.to_owned();
            pack.services.insert("svc".to_owned(), svc);
            let errors = validate(&pack).unwrap_err();
            assert!(
                errors.iter().any(|e| matches!(
                    e,
                    ValidationError::Service { message, .. } if message.contains("query string")
                )),
                "{base_url}: {errors:?}"
            );
        }
    }

    #[test]
    fn wrong_version_is_rejected() {
        let mut pack = empty_pack();
        pack.version = 999;
        let errors = validate(&pack).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|e| matches!(e, ValidationError::UnsupportedVersion { .. }))
        );
    }

    /// A pack carries no authorization to smuggle a credential-shaped value through
    /// (see this module's own doc), but the heuristic still has to catch one pasted into a field
    /// a pack author fully controls, like an api_call's own fixed query parameters.
    #[test]
    fn credential_shaped_value_is_rejected() {
        let mut pack = empty_pack();
        pack.services.insert("svc".to_owned(), service());
        pack.api_calls.insert(
            "call".to_owned(),
            crate::pack::PackApiCall {
                service: "svc".to_owned(),
                method: "GET".to_owned(),
                path_template: "/things".to_owned(),
                // A live-looking token where a definer-fixed value belongs.
                query_fixed: BTreeMap::from([(
                    "token".to_owned(),
                    "ghp_aBcDeFgHiJkLmNoPqRsT1234567890".to_owned(),
                )]),
                body_template: None,
                access: "read".to_owned(),
                idempotent: true,
                projection: None,
                pagination: crate::pack::PackPagination::None,
                timeout_ms: None,
                max_response_bytes: None,
                params: Vec::new(),
                tags: BTreeSet::new(),
                description: None,
            },
        );
        let errors = validate(&pack).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|e| matches!(e, ValidationError::Credential { .. }))
        );
    }
}
