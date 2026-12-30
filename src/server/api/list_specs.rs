//! What each definition list filters, searches and sorts by (issue #64) — the facets and text of
//! the SPA's #53 list views, so their URL keys keep working with server paging. Every list
//! here sorts by `slug` and `scope` (space first, then each owner's), defaulting to `scope`;
//! the tie-break is the slug, unique per kind across every scope.

use super::access::ScopeView;
use super::authorizations::AuthorizationView;
use super::dto::{
    AgentView, ApiCallView, CommandView, EndpointView, ScriptView, ServiceView, SkillView,
};
use super::external_apps::{ClientAuthDto, ExternalAppView};
use super::instances::InstanceView;
use super::list_page::{Listed, or_none, scope_facet, scope_sort};
use super::list_query::{ACCESS, Facet, ListSpec, Order, SCOPE, VERSION};

const fn definitions(facets: &'static [Facet], sorts: &'static [&'static str]) -> ListSpec {
    ListSpec {
        tags: true,
        text: true,
        facets,
        sorts,
        default_sort: "scope",
        default_order: Order::Asc,
    }
}

const SLUG_SCOPE: &[&str] = &["slug", "scope"];

fn sort_of(slug: &str, scope: &ScopeView, field: &str) -> String {
    match field {
        "scope" => scope_sort(scope.scope, scope.owner_id),
        _ => slug.to_owned(),
    }
}

/// `access` of a script or command: anything but `read` is a write (`declaredAccess`).
fn access(a: &str) -> Vec<String> {
    vec![if a == "read" { "read" } else { "write" }.to_owned()]
}

/// The `Listed` methods every definition view shares; `$text`, `$facet` and `$sort` add its own.
macro_rules! definition {
    ($view:ty, $spec:expr, |$r:ident| $text:expr, |$fr:ident, $fk:ident| $facet:expr,
     |$sr:ident, $sk:ident| $sort:expr) => {
        impl Listed for $view {
            const SPEC: ListSpec = $spec;
            fn text(&self) -> Vec<&str> {
                let $r = self;
                $text
            }
            fn facet(&self, key: &str) -> Vec<String> {
                if let Some(v) = scope_facet(&self.scope, key) {
                    return v;
                }
                let ($fr, $fk) = (self, key);
                $facet
            }
            fn sort_key(&self, field: &str) -> String {
                let ($sr, $sk) = (self, field);
                $sort.unwrap_or_else(|| sort_of(&self.slug, &self.scope, field))
            }
            fn id(&self) -> String {
                self.slug.clone()
            }
        }
    };
}

fn opt(s: &Option<String>) -> &str {
    s.as_deref().unwrap_or_default()
}

definition!(
    ServiceView,
    definitions(&[SCOPE, VERSION], SLUG_SCOPE),
    |r| vec![r.slug.as_str(), r.def.base_url.as_str()],
    |_r, _k| Vec::new(),
    |_r, _k| None
);

definition!(
    ApiCallView,
    definitions(
        &[
            SCOPE,
            VERSION,
            Facet::free("service"),
            Facet::free("method"),
            ACCESS
        ],
        &["slug", "scope", "service"]
    ),
    |r| vec![
        r.slug.as_str(),
        r.def.service.as_str(),
        r.def.path_template.as_str(),
        opt(&r.def.description)
    ],
    |r, k| match k {
        "service" => or_none(Some(r.def.service.as_str())),
        "method" => or_none(Some(r.def.method.as_str())),
        "access" => access(&r.def.access),
        _ => Vec::new(),
    },
    |r, k| (k == "service").then(|| r.def.service.clone())
);

definition!(
    ScriptView,
    definitions(&[SCOPE, VERSION, ACCESS], SLUG_SCOPE),
    |r| {
        let mut t = vec![r.slug.as_str(), opt(&r.def.description)];
        t.extend(r.def.instances.iter().map(String::as_str));
        t
    },
    |r, k| if k == "access" {
        access(&r.def.access)
    } else {
        Vec::new()
    },
    |_r, _k| None
);

definition!(
    CommandView,
    definitions(&[SCOPE, VERSION, ACCESS], SLUG_SCOPE),
    |r| {
        let mut t = vec![r.slug.as_str(), opt(&r.def.description)];
        t.extend(r.def.script.iter().map(String::as_str));
        t
    },
    |r, k| if k == "access" {
        access(&r.def.access)
    } else {
        Vec::new()
    },
    |_r, _k| None
);

definition!(
    EndpointView,
    definitions(
        &[
            SCOPE,
            VERSION,
            Facet::of("enabled", &["enabled", "disabled"]),
            Facet::of("ceiling", &["read", "write"]),
        ],
        SLUG_SCOPE
    ),
    |r| vec![r.slug.as_str(), opt(&r.def.instructions)],
    |r, k| match k {
        "enabled" => vec![if r.def.enabled { "enabled" } else { "disabled" }.to_owned()],
        "ceiling" => or_none(Some(r.def.write_ceiling.as_str())),
        _ => Vec::new(),
    },
    |_r, _k| None
);

definition!(
    SkillView,
    definitions(&[SCOPE, VERSION], SLUG_SCOPE),
    |r| vec![r.slug.as_str(), r.def.description.as_str()],
    |_r, _k| Vec::new(),
    |_r, _k| None
);

definition!(
    AgentView,
    definitions(
        &[
            SCOPE,
            VERSION,
            Facet::of("mode", &["oneshot", "session"]),
            Facet::free("model"),
        ],
        &["slug", "scope", "model"]
    ),
    |r| vec![
        r.slug.as_str(),
        r.def.model.as_str(),
        opt(&r.def.description)
    ],
    |r, k| match k {
        "mode" => or_none(Some(r.def.mode.as_str())),
        "model" => or_none(Some(r.def.model.as_str())),
        _ => Vec::new(),
    },
    |r, k| (k == "model").then(|| r.def.model.clone())
);

definition!(
    InstanceView,
    definitions(
        &[
            SCOPE,
            VERSION,
            Facet::free("service"),
            Facet::free("authorization"),
        ],
        &["slug", "scope", "service"]
    ),
    |r| vec![
        r.slug.as_str(),
        opt(&r.def.service),
        opt(&r.def.authorization),
        opt(&r.def.bound_origin)
    ],
    |r, k| match k {
        // A broken instance's service was deleted (the SPA's facet reads it the same way).
        "service" if r.broken => vec!["broken".to_owned()],
        "service" => or_none(r.def.service.as_deref()),
        "authorization" => or_none(r.def.authorization.as_deref()),
        _ => Vec::new(),
    },
    |r, k| (k == "service").then(|| opt(&r.def.service).to_owned())
);

definition!(
    AuthorizationView,
    definitions(
        &[
            SCOPE,
            VERSION,
            Facet::of("kind", &["delegated", "app", "token"]),
            Facet::of("status", &["active", "expired", "revoked"]),
        ],
        &["slug", "scope", "kind", "expires_at"]
    ),
    |r| vec![r.slug.as_str(), opt(&r.app), r.kind],
    |r, k| match k {
        "kind" => vec![r.kind.to_owned()],
        "status" => vec![r.status.to_owned()],
        _ => Vec::new(),
    },
    |r, k| match k {
        "kind" => Some(r.kind.to_owned()),
        "expires_at" => Some(r.expires_at.map(|t| t.to_rfc3339()).unwrap_or_default()),
        _ => None,
    }
);

fn client_auth(c: ClientAuthDto) -> &'static str {
    match c {
        ClientAuthDto::Secret => "secret",
        ClientAuthDto::Federated => "federated",
    }
}

definition!(
    ExternalAppView,
    definitions(
        &[
            SCOPE,
            VERSION,
            Facet::of("client_auth", &["secret", "federated"]),
        ],
        &["slug", "scope", "issuer"]
    ),
    |r| vec![r.slug.as_str(), r.issuer.as_str(), r.client_id.as_str()],
    |r, k| if k == "client_auth" {
        vec![client_auth(r.client_auth).to_owned()]
    } else {
        Vec::new()
    },
    |r, k| (k == "issuer").then(|| r.issuer.clone())
);
