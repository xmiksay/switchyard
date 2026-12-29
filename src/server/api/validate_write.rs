//! The pre-write gate every definition CRUD route in `server::api` funnels through, **except**
//! `authorizations.rs`, `instances.rs` and `external_apps.rs`: build a [`Pack`] snapshot of *every* definition currently in the
//! database, apply the one pending change this request wants to make, and run
//! [`crate::pack::validate`] over the result — the same function `switchyard import` runs, so a
//! hand-authored YAML pack and a form submission are held to identical rules (URL templates
//! compile, projections compile, endpoint items and a script's `instances` manifest exist, a
//! service's own origin is in its allowlist — see that module's own doc for the full list).
//! Reporting *every* failure in one pass, not just the first, is the entire reason this
//! revalidates the whole definition set instead of just the one item being written: someone
//! fixing a form should see everything wrong with it at once. Only the failures the change
//! *introduces* refuse it, though (issue #52): what the scope already had is not this change's.
//!
//! **Authorizations and instance bindings don't go through here** because a pack carries no
//! authorization at all (see `pack`'s own module doc) — there is nothing in a `Pack` for a
//! `PendingChange` to edit or for [`crate::pack::validate`] to check. Those routes check live
//! instead (the stores' scope rules; `resolve::instance_bind` compares `bound_origin` against
//! the service's own row).
//!
//! A useful side effect: because the snapshot always includes every *other* definition unchanged,
//! removing an entity (a `Remove*` variant) and revalidating catches a now-dangling reference
//! (a script whose manifest instance just disappeared, an endpoint alias pointing at nothing)
//! *before* the delete ever reaches the database, as a clean [`crate::server::error::ApiError::Validation`]
//! rather than a raw foreign-key violation.

use std::collections::BTreeSet;

use crate::model::Scope;

use crate::pack::snapshot::{build_full_pack, strip_broken};
use crate::pack::{Pack, PackApiCall, PackCommand, PackEndpoint, PackScript, PackService};
use crate::store::Stores;

/// One pending create/update/delete, expressed as the edit it makes to a full-database [`Pack`]
/// snapshot. A create and an update are the same variant (`Upsert*`) — both replace whatever the
/// pack's map holds at that slug, which is exactly "insert if absent, replace if present".
pub enum PendingChange {
    UpsertService(String, PackService),
    RemoveService(String),
    UpsertApiCall(String, PackApiCall),
    RemoveApiCall(String),
    UpsertScript(String, PackScript),
    RemoveScript(String),
    UpsertEndpoint(String, PackEndpoint),
    RemoveEndpoint(String),
    UpsertCommand(String, PackCommand),
    RemoveCommand(String),
    UpsertSkill(String, Box<crate::agent::SkillSpec>),
    RemoveSkill(String),
    UpsertAgent(String, Box<crate::agent::AgentSpec>),
    RemoveAgent(String),
}

/// Applies `change` to `pack` in place, then recomputes `pack.tags` from the (possibly just
/// changed) union of every api_call's and script's own tags — `pack::validate`'s tag-vocabulary
/// check compares `pack.tags` against exactly that union, and this API always derives the
/// vocabulary rather than asking a caller to keep it in sync by hand.
fn apply_change(pack: &mut Pack, change: PendingChange) {
    match change {
        PendingChange::UpsertService(slug, s) => {
            pack.services.insert(slug, s);
        }
        PendingChange::RemoveService(slug) => {
            pack.services.remove(&slug);
        }
        PendingChange::UpsertApiCall(slug, c) => {
            pack.api_calls.insert(slug, c);
        }
        PendingChange::RemoveApiCall(slug) => {
            pack.api_calls.remove(&slug);
        }
        PendingChange::UpsertScript(slug, s) => {
            pack.scripts.insert(slug, s);
        }
        PendingChange::RemoveScript(slug) => {
            pack.scripts.remove(&slug);
        }
        PendingChange::UpsertEndpoint(slug, e) => {
            pack.endpoints.insert(slug, e);
        }
        PendingChange::RemoveEndpoint(slug) => {
            pack.endpoints.remove(&slug);
        }
        PendingChange::UpsertCommand(slug, c) => {
            pack.commands.insert(slug, c);
        }
        PendingChange::RemoveCommand(slug) => {
            pack.commands.remove(&slug);
        }
        PendingChange::UpsertSkill(slug, s) => {
            pack.skills.insert(slug, *s);
        }
        PendingChange::RemoveSkill(slug) => {
            pack.skills.remove(&slug);
        }
        PendingChange::UpsertAgent(slug, a) => {
            pack.agents.insert(slug, *a);
        }
        PendingChange::RemoveAgent(slug) => {
            pack.agents.remove(&slug);
        }
    }
    crate::pack::snapshot::recompute_tags(pack);
}

/// Builds the full-database snapshot, applies `change`, and runs [`crate::pack::validate`] over
/// the result. `Ok(())` means the change is safe to persist; `Err` carries every failure found,
/// each already rendered to a message safe to return to a client (`pack::ValidationError`'s
/// `Display`, which never formats a credential — see that type's own tests).
pub async fn validate_change(
    stores: &Stores,
    scope: Scope,
    change: PendingChange,
) -> Result<(), Vec<String>> {
    let personal_image = match &change {
        PendingChange::UpsertCommand(_, c) => c.runner.image.is_some(),
        PendingChange::UpsertAgent(_, a) => a.runner.image.is_some(),
        _ => false,
    };
    if personal_image && !scope.is_space() {
        return Err(vec![crate::model::runner::PERSONAL_IMAGE.to_owned()]);
    }
    let (before, broken) = build_full_pack(stores, scope)
        .await
        .map_err(|e| vec![e.to_string()])?;
    let mut after = before.clone();
    apply_change(&mut after, change);
    strip_broken(&mut after, &broken);
    let messages = |pack: &Pack| -> BTreeSet<String> {
        crate::pack::validate(pack)
            .err()
            .map(|errors| errors.iter().map(|e| e.to_string()).collect())
            .unwrap_or_default()
    };
    let problems = messages(&after);
    if problems.is_empty() {
        return Ok(());
    }
    // Issue #52: only a problem this change introduces refuses it — one the scope already had
    // (a read endpoint listing a script m0018 made `write`) blocks neither an unrelated change
    // nor a partial fix. A pack rule's message names its object and item, so it is the key.
    let mut before = before;
    strip_broken(&mut before, &broken);
    crate::pack::snapshot::recompute_tags(&mut before);
    let existing = messages(&before);
    let new: Vec<String> = problems.difference(&existing).cloned().collect();
    if new.is_empty() { Ok(()) } else { Err(new) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::test_support::ScratchDb;
    use std::collections::{BTreeMap as Map, BTreeSet};

    fn service_body() -> PackService {
        PackService {
            base_url: "https://svc-validate-write.example.com/".to_owned(),
            origin_allowlist: BTreeSet::from(["https://svc-validate-write.example.com".to_owned()]),
            default_headers: Map::new(),
            timeout_ms: 5_000,
            max_concurrency: 4,
            rate_limit_per_min: None,
            max_response_bytes: 1_000_000,
        }
    }

    #[test]
    fn strip_broken_drops_only_references_to_broken_instances() {
        use crate::pack::{PackAliasTarget, PackEndpoint, PackEndpointItem};
        let mut pack: Pack = serde_norway::from_str(
            "version: 2\nendpoints:\n  ep:\n    items:\n      - instance: gone\n      - instance: ok\n    aliases:\n      a:\n        method: {instance: gone, method: m}\n      b:\n        method: {instance: ok, method: m}\nscripts:\n  s:\n    source: ''\n    output_schema: {}\n    instances: [gone, ok]\n",
        )
        .expect("test pack parses");
        strip_broken(&mut pack, &BTreeSet::from(["gone".to_owned()]));
        let ep: &PackEndpoint = &pack.endpoints["ep"];
        assert_eq!(ep.items, vec![PackEndpointItem::Instance("ok".to_owned())]);
        assert_eq!(
            ep.aliases.values().collect::<Vec<_>>(),
            vec![&PackAliasTarget::Method {
                instance: "ok".to_owned(),
                method: "m".to_owned()
            }]
        );
        assert_eq!(
            pack.scripts["s"].instances,
            BTreeSet::from(["ok".to_owned()])
        );
    }

    #[tokio::test]
    async fn a_valid_new_service_passes() {
        let Some(db) = ScratchDb::create().await.expect("scratch db") else {
            eprintln!("skipping: TEST_DATABASE_URL not set");
            return;
        };
        let stores = db.stores();
        let scope = crate::model::Scope::User(db.create_user().await.unwrap());
        let result = validate_change(
            &stores,
            scope,
            PendingChange::UpsertService("svc-validate-write".to_owned(), service_body()),
        )
        .await;
        assert!(result.is_ok(), "unexpected errors: {result:?}");
        db.teardown().await.unwrap();
    }

    #[tokio::test]
    async fn an_inconsistent_allowlist_is_rejected() {
        let Some(db) = ScratchDb::create().await.expect("scratch db") else {
            eprintln!("skipping: TEST_DATABASE_URL not set");
            return;
        };
        let stores = db.stores();
        let scope = crate::model::Scope::User(db.create_user().await.unwrap());
        let mut body = service_body();
        body.origin_allowlist = BTreeSet::new();
        let result = validate_change(
            &stores,
            scope,
            PendingChange::UpsertService("svc-validate-write-bad".to_owned(), body),
        )
        .await;
        assert!(result.unwrap_err().iter().any(|e| e.contains("allowlist")));
        db.teardown().await.unwrap();
    }
}
