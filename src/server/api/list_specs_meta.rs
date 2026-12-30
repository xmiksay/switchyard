//! What the plugin, tag, MCP grant and change-set lists filter, searches and sort by (issue #64)
//! — the facets and text of the SPA's #53 views, so their URL keys keep working.

use crate::versioning::ChangeKind;

use super::changes::SetView;
use super::grants::GrantView;
use super::list_page::Listed;
use super::list_query::{Facet, ListSpec, Order};
use super::list_specs_ops::{one, time};
use super::plugins_views::PluginSummary;
use super::tags::TagView;

impl Listed for PluginSummary {
    const SPEC: ListSpec = ListSpec {
        tags: true,
        text: true,
        facets: &[
            Facet::of("installed", &["installed", "not installed"]),
            Facet::of("pending", &["pending", "none"]),
        ],
        sorts: &["slug"],
        default_sort: "slug",
        default_order: Order::Asc,
    };
    fn text(&self) -> Vec<&str> {
        vec![self.slug.as_str(), self.description.as_str()]
    }
    fn facet(&self, key: &str) -> Vec<String> {
        match key {
            "installed" if self.installed.is_some() => one("installed"),
            "installed" => one("not installed"),
            "pending" => one(if self.pending_changes > 0 {
                "pending"
            } else {
                "none"
            }),
            _ => Vec::new(),
        }
    }
    fn sort_key(&self, _field: &str) -> String {
        self.slug.clone()
    }
    fn id(&self) -> String {
        self.slug.clone()
    }
}

impl Listed for TagView {
    const SPEC: ListSpec = ListSpec {
        tags: false,
        text: true,
        facets: &[Facet::of("colour", &["own", "default"])],
        sorts: &["slug", "name"],
        default_sort: "slug",
        default_order: Order::Asc,
    };
    fn text(&self) -> Vec<&str> {
        vec![
            self.slug.as_str(),
            self.name.as_str(),
            self.description.as_str(),
        ]
    }
    fn facet(&self, key: &str) -> Vec<String> {
        match key {
            "colour" => one(if self.color.is_some() {
                "own"
            } else {
                "default"
            }),
            _ => Vec::new(),
        }
    }
    fn sort_key(&self, field: &str) -> String {
        match field {
            "name" => self.name.to_lowercase(),
            _ => self.slug.clone(),
        }
    }
    fn id(&self) -> String {
        self.slug.clone()
    }
}

/// The SPA's `clientName`.
fn client_name(g: &GrantView) -> &str {
    g.client_name.as_deref().unwrap_or("unknown client")
}

impl Listed for GrantView {
    const SPEC: ListSpec = ListSpec {
        tags: false,
        text: true,
        facets: &[
            Facet::of("kind", &["mcp"]),
            Facet::free("client"),
            Facet::of("refreshed", &["refreshed", "never"]),
        ],
        sorts: &["created_at", "last_refreshed_at", "client"],
        default_sort: "created_at",
        default_order: Order::Desc,
    };
    fn text(&self) -> Vec<&str> {
        vec![client_name(self), self.id.as_str()]
    }
    fn facet(&self, key: &str) -> Vec<String> {
        match key {
            "kind" => one(&self.kind),
            "client" => one(client_name(self)),
            "refreshed" if self.last_refreshed_at.is_some() => one("refreshed"),
            "refreshed" => one("never"),
            _ => Vec::new(),
        }
    }
    fn sort_key(&self, field: &str) -> String {
        match field {
            "last_refreshed_at" => time(self.last_refreshed_at),
            "client" => client_name(self).to_lowercase(),
            _ => self.created_at.to_rfc3339(),
        }
    }
    fn id(&self) -> String {
        self.id.clone()
    }
}

fn change_str(c: ChangeKind) -> &'static str {
    match c {
        ChangeKind::Created => "created",
        ChangeKind::Modified => "modified",
        ChangeKind::Deleted => "deleted",
        ChangeKind::Repinned => "repinned",
    }
}

impl Listed for SetView {
    const SPEC: ListSpec = ListSpec {
        tags: false,
        text: true,
        facets: &[
            Facet::of(
                "kind",
                &[
                    "external_app",
                    "authorization",
                    "service",
                    "instance",
                    "skill",
                    "command",
                    "agent",
                    "script",
                    "endpoint",
                ],
            ),
            Facet::of("change", &["created", "modified", "deleted", "repinned"]),
            Facet::free("author"),
            Facet::free("plugin"),
        ],
        sorts: &["updated_at"],
        default_sort: "updated_at",
        default_order: Order::Desc,
    };
    fn text(&self) -> Vec<&str> {
        self.entries
            .iter()
            .flat_map(|e| [e.slug.as_str(), e.kind.as_str()])
            .collect()
    }
    /// A set carries a value when any of its entries does; `kind` leaves re-pinned dependents
    /// out, like the SPA's `changeSetFacets`.
    fn facet(&self, key: &str) -> Vec<String> {
        let e = self.entries.iter();
        match key {
            "kind" => e
                .filter(|e| e.change != ChangeKind::Repinned)
                .map(|e| e.kind.as_str().to_owned())
                .collect(),
            "change" => e.map(|e| change_str(e.change).to_owned()).collect(),
            "author" => e
                .map(|e| {
                    e.author
                        .map_or_else(|| "none".to_owned(), |a| a.to_string())
                })
                .collect(),
            "plugin" => e
                .map(|e| {
                    e.plugin
                        .as_ref()
                        .map_or("none", |p| p.slug.as_str())
                        .to_owned()
                })
                .collect(),
            _ => Vec::new(),
        }
    }
    /// Its latest entry's.
    fn sort_key(&self, _field: &str) -> String {
        time(self.entries.iter().map(|e| e.updated_at).max())
    }
    fn id(&self) -> String {
        self.set_hash.clone()
    }
}
