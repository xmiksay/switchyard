//! The one list contract (issue #64): every `/api` list, any `/api/v1` list and every MCP
//! control-plane `*.list` takes the same filter, sort and paging parameters and answers the same
//! [`Page`] envelope. A list declares what it accepts in a [`ListSpec`]; [`ListQuery`] parses a
//! request against it — a URL query with repeated keys (`?tag=a&tag=b`) or an MCP tool's JSON
//! arguments (a string or an array per key) — and refuses anything the list does not take.
//!
//! Values within one key are alternatives (OR), keys combine with AND; `tag` follows `tag_mode`
//! (`any`, the default, or `all`). `q` is case-insensitive text: whitespace-separated terms,
//! each of which must occur. [`super::list_page`] applies a query.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::Value;

use crate::model::ScopeKind;

use super::ApiError;

pub(crate) const DEFAULT_LIMIT: u64 = 50;
pub(crate) const MAX_LIMIT: u64 = 500;

/// Keys every list reads itself; any other key must be one of the list's facets.
const RESERVED: [&str; 7] = ["q", "tag", "tag_mode", "sort", "order", "offset", "limit"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Order {
    Asc,
    Desc,
}

/// One filter key of a list: its URL key and, for an enum, the values it takes (anything else
/// is `400`); `None` takes any value (a slug, a model name, …).
#[derive(Debug)]
pub(crate) struct Facet {
    pub key: &'static str,
    pub values: Option<&'static [&'static str]>,
    /// Picks the rows before the filter (script state's `partition`) — no value of a row, so
    /// it has no facet values (`list_facets`).
    pub picks: bool,
}

impl Facet {
    pub(crate) const fn of(key: &'static str, values: &'static [&'static str]) -> Self {
        Self {
            key,
            values: Some(values),
            picks: false,
        }
    }

    pub(crate) const fn free(key: &'static str) -> Self {
        Self {
            key,
            values: None,
            picks: false,
        }
    }

    pub(crate) const fn picker(key: &'static str) -> Self {
        Self {
            key,
            values: None,
            picks: true,
        }
    }

    /// An open-valued facet of a row: any value, offered by `list_facets`.
    pub(crate) const fn is_open(&self) -> bool {
        self.values.is_none() && !self.picks
    }
}

pub(crate) const SCOPE: Facet = Facet::of("scope", &["space", "personal"]);
/// A space object's draft state; a personal object is neither.
pub(crate) const VERSION: Facet = Facet::of("version", &["pending", "approved"]);
pub(crate) const ACCESS: Facet = Facet::of("access", &["read", "write"]);

/// What one list accepts.
#[derive(Debug)]
pub(crate) struct ListSpec {
    /// Takes `tag` / `tag_mode` (a taggable kind).
    pub tags: bool,
    /// Takes `q` (the run log has no text search).
    pub text: bool,
    pub facets: &'static [Facet],
    /// The fields `sort` may name; the first is not special — `default_sort` is.
    pub sorts: &'static [&'static str],
    pub default_sort: &'static str,
    pub default_order: Order,
}

/// A parsed list request.
#[derive(Debug, Clone)]
pub(crate) struct ListQuery {
    /// Lower-cased search terms; every one must occur.
    pub terms: Vec<String>,
    pub tags: BTreeSet<String>,
    pub all_tags: bool,
    pub facets: BTreeMap<&'static str, BTreeSet<String>>,
    pub sort: &'static str,
    pub order: Order,
    pub offset: u64,
    pub limit: u64,
    /// Only the matching rows count (facet values, #80): no sort, no tags read. Never from a
    /// request; `list_facets::prepare` sets it.
    pub count_only: bool,
}

/// A page of a list: its rows, how many rows match in all, and the window asked for.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Page<T> {
    pub items: Vec<T>,
    pub total: u64,
    pub offset: u64,
    pub limit: u64,
}

fn bad(m: String) -> ApiError {
    ApiError::BadRequest(m)
}

fn number(key: &str, v: &str) -> Result<u64, ApiError> {
    v.parse()
        .map_err(|_| bad(format!("{key} {v:?}: expected a non-negative integer")))
}

/// An offset fits a Postgres `bigint` (`i64`): a larger one is a `400`, never a SQL error.
fn offset(key: &str, v: &str) -> Result<u64, ApiError> {
    let n = number(key, v)?;
    if i64::try_from(n).is_err() {
        return Err(bad(format!("{key} {v:?}: at most {}", i64::MAX)));
    }
    Ok(n)
}

fn one_of<'a>(key: &str, v: &str, allowed: &[&'a str]) -> Result<&'a str, ApiError> {
    allowed.iter().find(|a| **a == v).copied().ok_or_else(|| {
        bad(format!(
            "{key} {v:?}: expected one of {}",
            allowed.join("|")
        ))
    })
}

impl ListQuery {
    /// A query over `pairs` (key, value), in order; an empty value is no value.
    pub(crate) fn parse(
        spec: &ListSpec,
        pairs: impl IntoIterator<Item = (String, String)>,
    ) -> Result<Self, ApiError> {
        let mut q = ListQuery {
            terms: Vec::new(),
            tags: BTreeSet::new(),
            all_tags: false,
            facets: BTreeMap::new(),
            sort: spec.default_sort,
            order: spec.default_order,
            offset: 0,
            limit: DEFAULT_LIMIT,
            count_only: false,
        };
        for (key, value) in pairs {
            if value.is_empty() {
                continue;
            }
            match key.as_str() {
                "q" if !spec.text => return Err(bad("q: this list has no text search".into())),
                "q" => q
                    .terms
                    .extend(value.split_whitespace().map(str::to_lowercase)),
                "tag" | "tag_mode" if !spec.tags => {
                    return Err(bad(format!("{key}: this list has no tags")));
                }
                "tag" => {
                    q.tags.insert(value);
                }
                "tag_mode" => q.all_tags = one_of(&key, &value, &["any", "all"])? == "all",
                "sort" => q.sort = one_of(&key, &value, spec.sorts)?,
                "order" => {
                    q.order = match one_of(&key, &value, &["asc", "desc"])? {
                        "asc" => Order::Asc,
                        _ => Order::Desc,
                    }
                }
                "offset" => q.offset = offset(&key, &value)?,
                "limit" => q.limit = number(&key, &value)?.min(MAX_LIMIT),
                _ => {
                    let facet = spec.facets.iter().find(|f| f.key == key).ok_or_else(|| {
                        let mut known: Vec<&str> = RESERVED.to_vec();
                        known.retain(|k| {
                            (spec.tags || !k.starts_with("tag")) && (spec.text || *k != "q")
                        });
                        known.extend(spec.facets.iter().map(|f| f.key));
                        bad(format!(
                            "unknown list parameter {key:?}; this list takes {}",
                            known.join(", ")
                        ))
                    })?;
                    if let Some(allowed) = facet.values {
                        one_of(&key, &value, allowed)?;
                    }
                    q.facets.entry(facet.key).or_default().insert(value);
                }
            }
        }
        Ok(q)
    }

    /// A URL query string (`RawQuery`), repeated keys kept.
    pub(crate) fn from_raw(spec: &ListSpec, raw: Option<&str>) -> Result<Self, ApiError> {
        let pairs = url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes()).into_owned();
        Self::parse(spec, pairs)
    }

    /// An MCP tool's arguments: each key a string, number, boolean or an array of them.
    pub(crate) fn from_args(spec: &ListSpec, args: &Value) -> Result<Self, ApiError> {
        let mut pairs = Vec::new();
        let obj = match args {
            Value::Null => return Self::parse(spec, pairs),
            Value::Object(o) => o,
            _ => return Err(bad("arguments must be an object".into())),
        };
        for (key, v) in obj {
            let values = match v {
                Value::Array(a) => a.iter().collect(),
                other => vec![other],
            };
            for v in values {
                let s = match v {
                    Value::Null => continue,
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    _ => return Err(bad(format!("{key}: expected a string or an array of them"))),
                };
                pairs.push((key.clone(), s));
            }
        }
        Self::parse(spec, pairs)
    }

    /// The values chosen for `key`, if any.
    pub(crate) fn values(&self, key: &str) -> Option<&BTreeSet<String>> {
        self.facets.get(key)
    }

    /// The one scope `scope` narrows to — what `access::visible_scopes` takes — or `None` when
    /// it names both or neither.
    pub(crate) fn scope_kind(&self) -> Option<ScopeKind> {
        let chosen = self.values("scope")?;
        match (chosen.contains("space"), chosen.contains("personal")) {
            (true, false) => Some(ScopeKind::Space),
            (false, true) => Some(ScopeKind::Personal),
            _ => None,
        }
    }

    /// A page of `total` rows over this window, holding `items`.
    pub(crate) fn page<T>(&self, items: Vec<T>, total: u64) -> Page<T> {
        Page {
            items,
            total,
            offset: self.offset,
            limit: self.limit,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SPEC: ListSpec = ListSpec {
        tags: true,
        text: true,
        facets: &[SCOPE, Facet::free("service")],
        sorts: &["slug", "scope"],
        default_sort: "scope",
        default_order: Order::Asc,
    };

    const UNTAGGED: ListSpec = ListSpec {
        tags: false,
        text: false,
        facets: &[],
        sorts: &["name"],
        default_sort: "name",
        default_order: Order::Desc,
    };

    fn raw(s: &str) -> Result<ListQuery, ApiError> {
        ListQuery::from_raw(&SPEC, Some(s))
    }

    fn message(e: ApiError) -> String {
        match e {
            ApiError::BadRequest(m) => m,
            other => panic!("expected a 400, got {other:?}"),
        }
    }

    #[test]
    fn defaults_come_from_the_spec() {
        let q = ListQuery::from_raw(&SPEC, None).unwrap();
        assert!(q.terms.is_empty() && q.tags.is_empty() && q.facets.is_empty());
        assert!(!q.all_tags);
        assert_eq!((q.sort, q.order), ("scope", Order::Asc));
        assert_eq!((q.offset, q.limit), (0, DEFAULT_LIMIT));
        let q = ListQuery::from_raw(&UNTAGGED, Some("")).unwrap();
        assert_eq!((q.sort, q.order), ("name", Order::Desc));
    }

    #[test]
    fn repeated_keys_collect_and_empty_values_are_ignored() {
        let q = raw("tag=a&tag=b&tag=&scope=space&scope=personal&service=crm").unwrap();
        assert_eq!(q.tags, BTreeSet::from(["a".into(), "b".into()]));
        assert_eq!(q.values("scope").unwrap().len(), 2);
        assert_eq!(q.scope_kind(), None);
        assert_eq!(
            q.values("service"),
            Some(&BTreeSet::from(["crm".to_owned()]))
        );
    }

    #[test]
    fn text_splits_into_lower_cased_terms() {
        let q = raw("q=Foo%20%20bar+BAZ").unwrap();
        assert_eq!(q.terms, vec!["foo", "bar", "baz"]);
    }

    #[test]
    fn one_scope_narrows_the_visible_scopes() {
        assert_eq!(
            raw("scope=personal").unwrap().scope_kind(),
            Some(ScopeKind::Personal)
        );
        assert_eq!(
            raw("scope=space").unwrap().scope_kind(),
            Some(ScopeKind::Space)
        );
        assert_eq!(raw("").unwrap().scope_kind(), None);
    }

    #[test]
    fn sort_order_paging_and_the_cap() {
        let q = raw("sort=slug&order=desc&offset=100&limit=9999&tag_mode=all").unwrap();
        assert_eq!((q.sort, q.order), ("slug", Order::Desc));
        assert_eq!((q.offset, q.limit), (100, MAX_LIMIT));
        assert!(q.all_tags);
        assert_eq!(raw("limit=0").unwrap().limit, 0);
    }

    #[test]
    fn refusals_name_the_problem() {
        assert!(message(raw("sort=bogus").unwrap_err()).contains("expected one of slug|scope"));
        assert!(message(raw("order=up").unwrap_err()).contains("asc|desc"));
        assert!(message(raw("scope=global").unwrap_err()).contains("space|personal"));
        assert!(message(raw("tag_mode=most").unwrap_err()).contains("any|all"));
        assert!(message(raw("offset=-1").unwrap_err()).contains("non-negative"));
        assert!(message(raw("limit=x").unwrap_err()).contains("non-negative"));
        let huge = message(raw("offset=18446744073709551615").unwrap_err());
        assert!(huge.contains("at most 9223372036854775807"), "{huge}");
        assert_eq!(
            raw("offset=9223372036854775807").unwrap().offset,
            i64::MAX as u64
        );
        let args = ListQuery::from_args(&SPEC, &json!({"offset": u64::MAX}));
        assert!(message(args.unwrap_err()).contains("at most"));
        let unknown = message(raw("colour=red").unwrap_err());
        assert!(unknown.contains("\"colour\"") && unknown.contains("service"));
        let untagged = message(ListQuery::from_raw(&UNTAGGED, Some("tag=a")).unwrap_err());
        assert!(untagged.contains("no tags"));
        let textless = message(ListQuery::from_raw(&UNTAGGED, Some("q=a")).unwrap_err());
        assert!(textless.contains("no text search"));
    }

    #[test]
    fn mcp_arguments_take_strings_arrays_and_numbers() {
        let args = json!({"tag": ["a", "b"], "tag_mode": "all", "q": "Mail", "scope": "space",
            "limit": 10, "offset": 20, "service": null});
        let q = ListQuery::from_args(&SPEC, &args).unwrap();
        assert_eq!(q.tags.len(), 2);
        assert!(q.all_tags);
        assert_eq!(q.terms, vec!["mail"]);
        assert_eq!((q.offset, q.limit), (20, 10));
        assert_eq!(q.scope_kind(), Some(ScopeKind::Space));
        assert!(q.values("service").is_none());
        let q = ListQuery::from_args(&SPEC, &json!({"tag": "a"})).unwrap();
        assert_eq!(q.tags.len(), 1);
        assert!(ListQuery::from_args(&SPEC, &Value::Null).is_ok());
        assert!(ListQuery::from_args(&SPEC, &json!({"tag": {"a": 1}})).is_err());
        assert!(ListQuery::from_args(&SPEC, &json!([1])).is_err());
    }
}
