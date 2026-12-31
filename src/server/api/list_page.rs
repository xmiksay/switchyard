//! Applying a [`ListQuery`] to rows the caller may already see (issue #64). The rows come from
//! a list's own visibility rule (`access::visible_scopes`, a role check, the caller's own), so
//! the filter, the sort and the total only ever narrow what the caller could read anyway.
//!
//! The tag filter runs in SQL ([`tagged_keys`], `store::TagStore::keys_tagged`) and is
//! intersected with the visible rows; the text, the facets, the sort and the window run in
//! memory over the composed rows ([`apply`]) — a space list is its approved rows overlaid with
//! pending versions, which no single query holds.

use std::collections::BTreeSet;

use crate::model::{ScopeKind, TagKind};
use crate::server::state::AppState;

use super::ApiError;
use super::access::ScopeView;
use super::list_query::{ListQuery, ListSpec, Order, Page};
use super::object_tags::{Tagged, tag_keyed};

/// A row of a filtered list.
pub(crate) trait Listed {
    const SPEC: ListSpec;
    /// What `q` searches (the SPA's `text:` of that list's view).
    fn text(&self) -> Vec<&str>;
    /// The values this row carries for facet `key` (one of `SPEC.facets`); empty matches none.
    fn facet(&self, key: &str) -> Vec<String>;
    /// The row's key for sort field `field` (one of `SPEC.sorts`); compared as text, so a time
    /// is RFC 3339 in UTC and a missing value is empty (first ascending) — unless
    /// [`Self::sorts_last`] says otherwise.
    fn sort_key(&self, field: &str) -> String;
    /// The row has no value for `field` and goes after every row that has one, in either order
    /// (a state entry that never expires, issue #86).
    fn sorts_last(&self, _field: &str) -> bool {
        false
    }
    /// Unique within the list: the tie-break that keeps pages from overlapping.
    fn id(&self) -> String;
}

/// `scope` and `version` of a definition view; `None` for any other key.
pub(crate) fn scope_facet(scope: &ScopeView, key: &str) -> Option<Vec<String>> {
    match key {
        "scope" => Some(vec![scope_str(scope.scope).to_owned()]),
        "version" => Some(match (&scope.pending, scope.scope) {
            (Some(_), _) => vec!["pending".to_owned()],
            (None, ScopeKind::Space) => vec!["approved".to_owned()],
            (None, ScopeKind::Personal) => Vec::new(),
        }),
        _ => None,
    }
}

pub(crate) fn scope_str(kind: ScopeKind) -> &'static str {
    match kind {
        ScopeKind::Space => "space",
        ScopeKind::Personal => "personal",
    }
}

/// The `scope` sort key: the space first, then each owner's personal objects together.
pub(crate) fn scope_sort(kind: ScopeKind, owner: Option<uuid::Uuid>) -> String {
    match (kind, owner) {
        (ScopeKind::Space, _) => "0".to_owned(),
        (ScopeKind::Personal, Some(o)) => format!("1:{o}"),
        (ScopeKind::Personal, None) => "1".to_owned(),
    }
}

/// `None` or `""` reads as `none`, like the SPA's `fieldFacet`.
pub(crate) fn or_none(v: Option<&str>) -> Vec<String> {
    vec![v.filter(|s| !s.is_empty()).unwrap_or("none").to_owned()]
}

fn matches<V: Listed>(q: &ListQuery, row: &V) -> bool {
    if !q.terms.is_empty() {
        let hay = row.text().join("\u{0}").to_lowercase();
        if !q.terms.iter().all(|t| hay.contains(t.as_str())) {
            return false;
        }
    }
    q.facets
        .iter()
        .all(|(key, chosen)| row.facet(key).iter().any(|v| chosen.contains(v)))
}

/// Filters (text and facets — not tags), sorts and cuts the window: the pure half.
/// A count-only query keeps every match, unsorted.
pub(crate) fn apply<V: Listed>(q: &ListQuery, rows: Vec<V>) -> Page<V> {
    if q.count_only {
        let items: Vec<V> = rows.into_iter().filter(|r| matches(q, r)).collect();
        let total = items.len() as u64;
        return q.page(items, total);
    }
    let mut keyed: Vec<(bool, String, String, V)> = rows
        .into_iter()
        .filter(|r| matches(q, r))
        .map(|r| (r.sorts_last(q.sort), r.sort_key(q.sort), r.id(), r))
        .collect();
    keyed.sort_by(|a, b| {
        let by_field = a.1.cmp(&b.1);
        let by_field = match q.order {
            Order::Asc => by_field,
            Order::Desc => by_field.reverse(),
        };
        a.0.cmp(&b.0).then(by_field).then_with(|| a.2.cmp(&b.2))
    });
    let total = keyed.len() as u64;
    let items = keyed
        .into_iter()
        .skip(usize::try_from(q.offset).unwrap_or(usize::MAX))
        .take(usize::try_from(q.limit).unwrap_or(usize::MAX))
        .map(|(_, _, _, r)| r)
        .collect();
    q.page(items, total)
}

/// The keys of the objects of `kind` the tag filter keeps; `None` when there is no tag filter.
pub(crate) async fn tagged_keys(
    state: &AppState,
    kind: TagKind,
    q: &ListQuery,
) -> Result<Option<BTreeSet<String>>, ApiError> {
    if q.tags.is_empty() {
        return Ok(None);
    }
    state
        .stores()
        .tag()
        .keys_tagged(kind, &q.tags, q.all_tags)
        .await
        .map(Some)
        .map_err(ApiError::from_store)
}

struct Keyed<V> {
    key: String,
    row: V,
}

impl<V: Listed> Listed for Keyed<V> {
    const SPEC: ListSpec = V::SPEC;
    fn text(&self) -> Vec<&str> {
        self.row.text()
    }
    fn facet(&self, key: &str) -> Vec<String> {
        self.row.facet(key)
    }
    fn sort_key(&self, field: &str) -> String {
        self.row.sort_key(field)
    }
    fn id(&self) -> String {
        self.row.id()
    }
}

/// The page of a taggable list whose tag key is not on the row (a variable's): filter by tag in
/// SQL, the rest in memory, then read the tags of the page's rows only.
pub(crate) async fn page_keyed<V: Listed>(
    state: &AppState,
    kind: TagKind,
    q: &ListQuery,
    rows: Vec<(String, V)>,
) -> Result<Page<Tagged<V>>, ApiError> {
    let keep = tagged_keys(state, kind, q).await?;
    let rows = rows
        .into_iter()
        .filter(|(k, _)| keep.as_ref().is_none_or(|keep| keep.contains(k)))
        .map(|(key, row)| Keyed { key, row })
        .collect();
    let page = apply(q, rows);
    let keyed: Vec<_> = page.items.into_iter().map(|k| (k.key, k.row)).collect();
    let items = if q.count_only {
        let untagged = |(_, view)| Tagged {
            view,
            tags: Vec::new(),
        };
        keyed.into_iter().map(untagged).collect()
    } else {
        tag_keyed(state, kind, keyed).await?
    };
    Ok(q.page(items, page.total))
}

/// [`page_keyed`] for rows that name their own key (a slug, an id).
pub(crate) async fn page_tagged<V: Listed>(
    state: &AppState,
    kind: TagKind,
    q: &ListQuery,
    rows: Vec<V>,
    key: impl Fn(&V) -> String,
) -> Result<Page<Tagged<V>>, ApiError> {
    let keyed = rows.into_iter().map(|r| (key(&r), r)).collect();
    page_keyed(state, kind, q, keyed).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::api::list_query::{Facet, SCOPE};

    #[derive(Debug, PartialEq)]
    struct Row {
        slug: &'static str,
        space: bool,
        service: Option<&'static str>,
        note: &'static str,
    }

    impl Listed for Row {
        const SPEC: ListSpec = ListSpec {
            tags: true,
            text: true,
            facets: &[SCOPE, Facet::free("service")],
            sorts: &["slug", "scope", "service"],
            default_sort: "scope",
            default_order: Order::Asc,
        };
        fn text(&self) -> Vec<&str> {
            vec![self.slug, self.note]
        }
        fn facet(&self, key: &str) -> Vec<String> {
            match key {
                "scope" => vec![if self.space { "space" } else { "personal" }.to_owned()],
                "service" => or_none(self.service),
                _ => Vec::new(),
            }
        }
        fn sort_key(&self, field: &str) -> String {
            match field {
                "scope" => if self.space { "0" } else { "1" }.to_owned(),
                "service" => self.service.unwrap_or_default().to_owned(),
                _ => self.slug.to_owned(),
            }
        }
        fn id(&self) -> String {
            self.slug.to_owned()
        }
    }

    fn rows() -> Vec<Row> {
        let row = |slug, space, service, note| Row {
            slug,
            space,
            service,
            note,
        };
        vec![
            row("d-mail", false, Some("mail"), "Send a Message"),
            row("a-crm", true, Some("crm"), "list leads"),
            row("c-crm", false, Some("crm"), "update a lead"),
            row("b-none", true, None, "nothing"),
        ]
    }

    fn slugs(q: &str) -> (Vec<&'static str>, u64) {
        let q = ListQuery::from_raw(&Row::SPEC, Some(q)).unwrap();
        let page = apply(&q, rows());
        (page.items.iter().map(|r| r.slug).collect(), page.total)
    }

    #[test]
    fn default_order_is_scope_then_the_tie_break() {
        assert_eq!(slugs("").0, ["a-crm", "b-none", "c-crm", "d-mail"]);
    }

    #[test]
    fn text_terms_must_all_occur_case_insensitively() {
        assert_eq!(slugs("q=LEAD"), (vec!["a-crm", "c-crm"], 2));
        assert_eq!(slugs("q=lead+update"), (vec!["c-crm"], 1));
        assert_eq!(slugs("q=message+mail"), (vec!["d-mail"], 1));
        assert_eq!(slugs("q=zzz").1, 0);
    }

    #[test]
    fn values_of_a_key_or_and_keys_and() {
        assert_eq!(slugs("service=crm&service=mail").1, 3);
        assert_eq!(slugs("service=crm&scope=personal"), (vec!["c-crm"], 1));
        assert_eq!(slugs("service=none"), (vec!["b-none"], 1));
    }

    #[test]
    fn sort_desc_keeps_the_tie_break_ascending() {
        assert_eq!(
            slugs("sort=service&order=desc").0,
            ["d-mail", "a-crm", "c-crm", "b-none"]
        );
        assert_eq!(
            slugs("sort=slug&order=desc").0,
            ["d-mail", "c-crm", "b-none", "a-crm"]
        );
    }

    #[test]
    fn the_window_cuts_after_the_total() {
        assert_eq!(slugs("sort=slug&limit=2"), (vec!["a-crm", "b-none"], 4));
        assert_eq!(
            slugs("sort=slug&limit=2&offset=2"),
            (vec!["c-crm", "d-mail"], 4)
        );
        assert_eq!(slugs("offset=10"), (vec![], 4));
        assert_eq!(slugs("limit=0"), (vec![], 4));
    }

    #[test]
    fn scope_facet_reads_definition_views() {
        let space = ScopeView::from(crate::model::Scope::Space);
        assert_eq!(scope_facet(&space, "scope"), Some(vec!["space".to_owned()]));
        assert_eq!(
            scope_facet(&space, "version"),
            Some(vec!["approved".to_owned()])
        );
        let mine = ScopeView::from(crate::model::Scope::User(uuid::Uuid::nil()));
        assert_eq!(scope_facet(&mine, "version"), Some(Vec::new()));
        assert_eq!(scope_facet(&mine, "service"), None);
        assert!(scope_sort(ScopeKind::Space, None) < scope_sort(ScopeKind::Personal, None));
    }

    #[test]
    fn a_count_only_query_keeps_every_match_unwindowed() {
        let mut q = ListQuery::from_raw(&Row::SPEC, Some("service=crm&limit=1")).unwrap();
        assert!(!q.count_only, "never from a request");
        q.count_only = true;
        let page = apply(&q, rows());
        let mut got: Vec<&str> = page.items.iter().map(|r| r.slug).collect();
        got.sort_unstable();
        assert_eq!((got, page.total), (vec!["a-crm", "c-crm"], 2));
    }
}
