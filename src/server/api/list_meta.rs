//! Every list's contract as data (issue #80): the one source of the facet and sort enums the SPA
//! used to repeat. The test below renders it to `web/src/api/listMeta.json`, which the SPA
//! imports (key-sorted), and fails when the two drift; `LIST_META=overwrite` rewrites the file. There is no
//! runtime route: a contract changes only with a build.

use std::collections::BTreeMap;

use serde::Serialize;

use super::list_facets::{TOP, open_facets};
use super::list_index::LISTS;
use super::list_query::{DEFAULT_LIMIT, ListSpec, MAX_LIMIT, Order};

#[derive(Debug, Serialize)]
pub(crate) struct ListMeta {
    /// Takes `tag` / `tag_mode`.
    tags: bool,
    /// Takes `q`.
    text: bool,
    /// Each facet's values; `null` takes any value (or picks the rows, script state's
    /// `partition`).
    facets: BTreeMap<&'static str, Option<&'static [&'static str]>>,
    /// The facets `GET /api/facets/{list}/{field}` answers.
    open_facets: Vec<&'static str>,
    sorts: &'static [&'static str],
    default_sort: &'static str,
    default_order: &'static str,
}

#[derive(Debug, Serialize)]
pub(crate) struct Meta {
    default_limit: u64,
    max_limit: u64,
    /// How many values a facet-values answer holds at most.
    facet_top: usize,
    lists: BTreeMap<&'static str, ListMeta>,
}

fn list_meta(spec: &ListSpec) -> ListMeta {
    ListMeta {
        tags: spec.tags,
        text: spec.text,
        facets: spec.facets.iter().map(|f| (f.key, f.values)).collect(),
        open_facets: open_facets(spec),
        sorts: spec.sorts,
        default_sort: spec.default_sort,
        default_order: match spec.default_order {
            Order::Asc => "asc",
            Order::Desc => "desc",
        },
    }
}

pub(crate) fn meta() -> Meta {
    Meta {
        default_limit: DEFAULT_LIMIT,
        max_limit: MAX_LIMIT,
        facet_top: TOP,
        lists: LISTS.iter().map(|(n, s)| (*n, list_meta(s))).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/web/src/api/listMeta.json");

    #[test]
    fn the_spa_list_meta_matches_the_list_specs() {
        // Through a `Value`: its objects are key-sorted (no `preserve_order`), struct fields too.
        let value = serde_json::to_value(meta()).expect("meta serializes");
        let mut rendered = serde_json::to_string_pretty(&value).expect("meta renders");
        rendered.push('\n');
        if std::env::var("LIST_META").as_deref() == Ok("overwrite") {
            std::fs::write(PATH, &rendered).expect("write listMeta.json");
            return;
        }
        let committed = std::fs::read_to_string(PATH).unwrap_or_default();
        assert!(
            committed == rendered,
            "web/src/api/listMeta.json differs from the list specs — if the change is deliberate, \
             regenerate it: LIST_META=overwrite make test-unit"
        );
    }

    #[test]
    fn every_default_sort_is_a_sort_field() {
        for (name, spec) in LISTS {
            assert!(spec.sorts.contains(&spec.default_sort), "{name}");
        }
    }
}
