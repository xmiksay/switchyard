//! What is wrong with a scope as it stands (issue #52): the pack rules over every definition and
//! a plan for every endpoint, command and agent ([`scan`]) — for the space keyed, so a check can
//! tell a problem a change introduces from one the space already had ([`introduced`]); for the
//! Errors section (#88) by the object each is about.

use std::collections::BTreeMap;

use crate::model::{EndpointItem, Scope, Slug, TagKind};
use crate::pack::ValidationError;
use crate::resolve::ResolveError;
use crate::store::{Conn, StoreError, Stores};

/// Every problem, by a key → its message; a problem is the same when its key is ([`plan_key`]).
/// A pack rule's key is its message: it names the object and the item, and the pack check
/// reports every one. A plan failure's key is the object and its first error, so a change that
/// gives an object that already fails to plan a different error is refused, not approved unseen.
pub type Problems = BTreeMap<String, String>;

/// The key of `object`'s plan failure `err`. Its message, except for a write ceiling: an item
/// above endpoint `x`'s ceiling is keyed by `x` alone. A plan stops at the first such item, so
/// declaring it `read` moves the error to the next one — a repair, which must not read as a new
/// problem (or two broken scripts under one endpoint could never be fixed one at a time). Each
/// item above a ceiling is a pack rule of its own as well, so one newly listed is still caught;
/// one under another endpoint's ceiling (a nested endpoint, `endpoint()`) is another key.
fn plan_key(object: &str, err: &ResolveError) -> String {
    match err {
        ResolveError::AboveCeiling { endpoint, .. } => {
            format!("{object}: an item above endpoint {endpoint:?}'s write ceiling")
        }
        err => format!("{object}: {err}"),
    }
}

/// The definition a problem is about.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Subject {
    pub kind: TagKind,
    pub slug: String,
}

impl Subject {
    fn new(kind: TagKind, slug: &Slug) -> Self {
        Self {
            kind,
            slug: slug.as_str().to_owned(),
        }
    }

    /// `endpoint "a"`: how a message names it.
    fn label(&self) -> String {
        format!("{} {:?}", self.kind.as_str(), self.slug)
    }
}

/// One thing [`scan`] found.
#[derive(Debug)]
pub enum Found {
    /// A pack rule the scope breaks; `None` for one about no single definition.
    PackRule(Option<Subject>, ValidationError),
    /// An endpoint, command or agent that fails to plan.
    PlanFailed(Subject, ResolveError),
    /// The store failed while planning it: not checked. The error stays for the caller to log
    /// or refuse with — never for a client.
    Unchecked(Subject, String),
}

/// Everything wrong with `scope`'s definitions: the pack rules over all of them, and a plan for
/// every endpoint, command and agent — what an approval checks the space against and what the
/// Errors section lists (#88). `Err` only when the definitions cannot be read. With
/// `stop_at_store_error` it ends at the first [`Found::Unchecked`]: inside a transaction a failed
/// query aborts it, so every later plan would fail too (Postgres) and say nothing.
pub async fn scan<C: Conn>(
    stores: &Stores<C>,
    scope: Scope,
    stop_at_store_error: bool,
) -> Result<Vec<Found>, StoreError> {
    let mut out: Vec<Found> = crate::pack::snapshot::scope_problems(stores, scope)
        .await?
        .into_iter()
        .map(|e| {
            let subject = e.subject().map(|(kind, slug)| Subject {
                kind,
                slug: slug.to_owned(),
            });
            Found::PackRule(subject, e)
        })
        .collect();
    for e in stores.endpoint().list_all(scope).await? {
        let plan = crate::resolve::build_plan(stores, scope, &e.slug).await;
        let subject = Subject::new(TagKind::Endpoint, &e.slug);
        if record(&mut out, subject, plan.map(drop)) && stop_at_store_error {
            return Ok(out);
        }
    }
    // A command no endpoint lists still runs through scripts and test runs (Fáze 4): its
    // setup instances must plan too (`token`/`app` instances only).
    for c in stores.command().list_all(scope).await? {
        let item = EndpointItem::Command(c.slug.clone());
        let plan = crate::resolve::build_package_plan(stores, scope, &item).await;
        let subject = Subject::new(TagKind::Command, &c.slug);
        if record(&mut out, subject, plan.map(drop)) && stop_at_store_error {
            return Ok(out);
        }
    }
    // Every agent plans (Fáze 7): nothing it reaches is delegated or personal, its setup
    // instances stay on their origins.
    for a in stores.agent().list_all(scope).await? {
        let plan = crate::resolve::agent::agent_package(stores, scope, &a.slug).await;
        let subject = Subject::new(TagKind::Agent, &a.slug);
        if record(&mut out, subject, plan.map(drop)) && stop_at_store_error {
            return Ok(out);
        }
    }
    Ok(out)
}

/// Adds `subject`'s plan result to `out`; `true` when the store failed planning it.
fn record(out: &mut Vec<Found>, subject: Subject, plan: Result<(), ResolveError>) -> bool {
    match plan {
        Ok(()) => false,
        Err(ResolveError::Store(e)) => {
            out.push(Found::Unchecked(subject, e));
            true
        }
        Err(err) => {
            out.push(Found::PlanFailed(subject, err));
            false
        }
    }
}

/// The space's problems in `stores`. `Err` when the definitions cannot be read, or the store
/// failed planning one: an approval is refused rather than checked partly, at the first such
/// failure (it runs in the approval's transaction).
pub async fn space_problems<C: Conn>(stores: &Stores<C>) -> Result<Problems, Vec<String>> {
    let mut out = Problems::new();
    for found in scan(stores, Scope::Space, true)
        .await
        .map_err(|e| vec![e.to_string()])?
    {
        match found {
            Found::PackRule(_, e) => {
                let message = e.to_string();
                out.insert(message.clone(), message);
            }
            Found::PlanFailed(subject, err) => {
                let label = subject.label();
                out.insert(plan_key(&label, &err), format!("{label}: {err}"));
            }
            Found::Unchecked(_, e) => return Err(vec![e]),
        }
    }
    Ok(out)
}

/// The messages of the problems in `after` that `before` did not have.
pub fn introduced(before: &Problems, after: &Problems) -> Vec<String> {
    after
        .iter()
        .filter(|(key, _)| !before.contains_key(*key))
        .map(|(_, message)| message.clone())
        .collect()
}

/// Logs every problem the space has right now — at startup, so an operator finds what an upgrade
/// left broken (issue #52: a read endpoint listing a script m0018 made `write`) without waiting
/// for a caller to hit it. The endpoint's plan view (`GET /api/endpoints/{slug}/plan`) names the
/// same error.
pub async fn warn_space_problems<C: Conn>(stores: &Stores<C>) {
    match space_problems(stores).await {
        Ok(problems) => {
            for message in problems.values() {
                tracing::warn!(%message, "space definition does not check; fix it in a change set");
            }
        }
        Err(errors) => tracing::warn!(?errors, "could not check the space definitions"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn problems(messages: &[&str]) -> Problems {
        messages
            .iter()
            .map(|m| ((*m).to_owned(), (*m).to_owned()))
            .collect()
    }

    /// Issue #52: only what the change added counts; a fix, partial or whole, adds nothing.
    #[test]
    fn only_introduced_problems_count() {
        let before = problems(&["endpoint \"a\": x", "endpoint \"b\": x"]);
        assert!(introduced(&before, &problems(&["endpoint \"b\": x"])).is_empty());
        assert!(introduced(&before, &before).is_empty());
        assert_eq!(
            introduced(
                &before,
                &problems(&["endpoint \"a\": x", "endpoint \"c\": x"])
            ),
            vec!["endpoint \"c\": x".to_owned()]
        );
        assert_eq!(
            introduced(&Problems::new(), &problems(&["x"])),
            vec!["x".to_owned()]
        );
    }

    /// A different error on an object that already fails to plan is a new problem.
    #[test]
    fn a_different_error_on_a_broken_object_counts() {
        let before = problems(&["endpoint \"a\": lists a write script"]);
        let after = problems(&["endpoint \"a\": nests a broken endpoint"]);
        assert_eq!(
            introduced(&before, &after),
            vec!["endpoint \"a\": nests a broken endpoint".to_owned()]
        );
    }

    fn above(endpoint: &str, item: &str) -> ResolveError {
        ResolveError::AboveCeiling {
            endpoint: endpoint.to_owned(),
            kind: "script",
            item: item.to_owned(),
        }
    }

    /// The ceiling error moving to the endpoint's next item is the same problem; one under
    /// another endpoint's ceiling, or any other error, is not.
    #[test]
    fn a_ceiling_error_is_keyed_by_its_endpoint() {
        let key = |err: &ResolveError| plan_key("endpoint \"a\"", err);
        assert_eq!(key(&above("a", "s1")), key(&above("a", "s2")));
        assert_ne!(key(&above("a", "s1")), key(&above("b", "s1")));
        let other = ResolveError::ScriptNotFound {
            script: "s1".to_owned(),
        };
        assert_ne!(key(&above("a", "s1")), key(&other));
        assert_eq!(key(&other), "endpoint \"a\": script \"s1\" does not exist");
    }

    fn subject(slug: &str) -> Subject {
        Subject {
            kind: TagKind::Endpoint,
            slug: slug.to_owned(),
        }
    }

    /// A store failure is reported as such, so the approval path can stop at it.
    #[test]
    fn record_reports_a_store_failure() {
        let mut out = Vec::new();
        assert!(!record(&mut out, subject("a"), Ok(())));
        assert!(!record(&mut out, subject("b"), Err(above("b", "s"))));
        let store = ResolveError::Store("connection lost".to_owned());
        assert!(record(&mut out, subject("c"), Err(store)));
        assert!(matches!(
            out.as_slice(),
            [Found::PlanFailed(..), Found::Unchecked(..)]
        ));
    }
}
