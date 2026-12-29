//! What is wrong with the space as it stands (issue #52): the pack rules over every space
//! definition and a plan for every space endpoint, command and agent — keyed, so a check can
//! tell a problem a change introduces from one the space already had ([`introduced`]).

use std::collections::BTreeMap;

use crate::model::{EndpointItem, Scope};
use crate::resolve::ResolveError;
use crate::store::{Conn, Stores};

/// Every problem, by a stable key → its message. A pack rule's key is its message (it names the
/// object and the item, and the pack check reports every one). A plan stops at its first error,
/// so a plan failure is keyed by the object (`endpoint "x"`): an object that already failed to
/// plan still does — a partial fix may surface its next error — and it stays unserved until it
/// plans again, which a later change then has to make it do.
pub type Problems = BTreeMap<String, String>;

/// The space's problems in `stores`. `Err` only when the definitions cannot be read.
pub async fn space_problems<C: Conn>(stores: &Stores<C>) -> Result<Problems, Vec<String>> {
    let store = |e: &dyn std::fmt::Display| vec![e.to_string()];
    let mut out = Problems::new();
    for message in crate::pack::snapshot::scope_problems(stores, Scope::Space)
        .await
        .map_err(|e| store(&e))?
    {
        out.insert(message.clone(), message);
    }
    let mut plan_failed = |key: String, err: ResolveError| match err {
        ResolveError::Store(e) => Err(vec![e]),
        err => {
            let message = format!("{key}: {err}");
            out.insert(key, message);
            Ok(())
        }
    };
    for e in stores
        .endpoint()
        .list_all(Scope::Space)
        .await
        .map_err(|e| store(&e))?
    {
        if let Err(err) = crate::resolve::build_plan(stores, Scope::Space, &e.slug).await {
            plan_failed(format!("endpoint {:?}", e.slug.as_str()), err)?;
        }
    }
    // A command no endpoint lists still runs through scripts and test runs (Fáze 4): its
    // setup instances must plan too (`token`/`app` instances only).
    for c in stores
        .command()
        .list_all(Scope::Space)
        .await
        .map_err(|e| store(&e))?
    {
        let item = EndpointItem::Command(c.slug.clone());
        if let Err(err) = crate::resolve::build_package_plan(stores, Scope::Space, &item).await {
            plan_failed(format!("command {:?}", c.slug.as_str()), err)?;
        }
    }
    // Every space agent plans (Fáze 7): nothing it reaches is delegated or personal, its setup
    // instances stay on their origins.
    for a in stores
        .agent()
        .list_all(Scope::Space)
        .await
        .map_err(|e| store(&e))?
    {
        if let Err(err) = crate::resolve::agent::agent_package(stores, Scope::Space, &a.slug).await
        {
            plan_failed(format!("agent {:?}", a.slug.as_str()), err)?;
        }
    }
    Ok(out)
}

/// The messages of the problems in `after` that `before` did not have.
pub fn introduced(before: Problems, after: Problems) -> Vec<String> {
    after
        .into_iter()
        .filter(|(key, _)| !before.contains_key(key))
        .map(|(_, message)| message)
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

    fn problems(keys: &[&str]) -> Problems {
        keys.iter()
            .map(|k| ((*k).to_owned(), format!("{k}: msg")))
            .collect()
    }

    /// Issue #52: only what the change added counts; a fix, partial or whole, adds nothing.
    #[test]
    fn only_introduced_problems_count() {
        let before = problems(&["endpoint \"a\"", "endpoint \"b\""]);
        assert!(introduced(before.clone(), problems(&["endpoint \"b\""])).is_empty());
        assert!(introduced(before.clone(), before.clone()).is_empty());
        assert_eq!(
            introduced(before, problems(&["endpoint \"a\"", "endpoint \"c\""])),
            vec!["endpoint \"c\": msg".to_owned()]
        );
        assert_eq!(
            introduced(Problems::new(), problems(&["x"])),
            vec!["x: msg".to_owned()]
        );
    }
}
