//! Paging the broken-state list (#67) with tags (#53): unlike every other taggable list it holds
//! several kinds, so the tag filter and the page's tags are read per kind of object
//! (`StateKind::tag_kind`), over the rows the caller is already shown.

use std::collections::{BTreeMap, BTreeSet};

use crate::server::state::AppState;

use super::ApiError;
use super::errors_view::{StateItem, StateKind};
use super::list_page::{apply, tagged_keys};
use super::list_query::{ListQuery, Page};
use super::object_tags::Tagged;

/// Filters (tags in SQL per kind, the rest in memory), sorts and pages `items`, then tags the
/// page's rows.
pub(super) async fn page_state(
    state: &AppState,
    q: &ListQuery,
    items: Vec<StateItem>,
) -> Result<Page<Tagged<StateItem>>, ApiError> {
    let items = if q.tags.is_empty() {
        items
    } else {
        let mut keep: BTreeMap<StateKind, BTreeSet<String>> = BTreeMap::new();
        let kinds: BTreeSet<StateKind> = items.iter().map(|i| i.kind).collect();
        for kind in kinds {
            let keys = tagged_keys(state, kind.tag_kind(), q).await?;
            keep.insert(kind, keys.unwrap_or_default());
        }
        items
            .into_iter()
            .filter(|i| keep.get(&i.kind).is_some_and(|k| k.contains(&i.key)))
            .collect()
    };
    let page = apply(q, items);
    let mut keys: BTreeMap<StateKind, Vec<String>> = BTreeMap::new();
    for i in &page.items {
        keys.entry(i.kind).or_default().push(i.key.clone());
    }
    let mut tags: BTreeMap<(StateKind, String), Vec<String>> = BTreeMap::new();
    for (kind, keys) in keys {
        let of = state.stores().tag().of_keys(kind.tag_kind(), keys).await;
        for (key, slugs) in of.map_err(ApiError::from_store)? {
            tags.insert((kind, key), slugs);
        }
    }
    let items = page
        .items
        .into_iter()
        .map(|view| Tagged {
            // One object can hold several rows (one per problem code): each carries its tags.
            tags: tags
                .get(&(view.kind, view.key.clone()))
                .cloned()
                .unwrap_or_default(),
            view,
        })
        .collect();
    Ok(q.page(items, page.total))
}
