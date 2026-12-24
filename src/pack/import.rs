//! Imports a validated [`Pack`] into the database: upsert by slug, last write wins (this crate
//! doesn't version definitions — see `lib.rs`'s invariant table). Writes happen in FK dependency
//! order — services, api_calls, scripts, endpoints — because each step's upsert resolves the
//! previous steps' rows by slug (a script's `callable` needs its api_calls already committed,
//! ...). A pack carries no auth providers at all (see `pack`'s own module doc), so an endpoint's
//! `auth_providers` scope — if the caller set one on the live row already, since that field is
//! still part of the wire shape the read-write admin API reuses — resolves against whatever
//! providers already exist for `scope`, not against anything this import writes; a scope
//! entry naming a provider that doesn't exist yet fails the whole import with a store error
//! rather than silently dropping it. Child rows (params, tag membership, `script_api_calls`,
//! `endpoint_aliases`, `endpoint_auth_providers`) are never patched incrementally: every
//! aggregate's own `update()` always replaces its full child-row set from the value just written
//! (`store::api_call::update`, `store::script::update`, `store::endpoint::update` all do this
//! already), so an import can never leave a stale param or tag membership behind.
//!
//! One thing this module deliberately does **not** achieve, documented here rather than glossed
//! over: a single Postgres transaction spanning the whole import, with
//! `meta.definitions_generation` bumped exactly once. Every `*Store::create`/`update` opens and
//! commits its own transaction on its own connection (e.g. `store::service::create` calls
//! `self.db.begin()`), with no way to hand it an already-open one, and each one bumps the
//! generation counter itself (`MetaStore::bump_generation_in`, inside that same per-row
//! transaction). Neither limitation is fixable from `pack/` alone — it would need a
//! transaction-accepting variant of every `*Store::create`/`update`, which is a `store/` change.
//! Concretely, what that means for a caller:
//! - `meta.definitions_generation` bumps once per row written, not once per import. Harmless —
//!   every bump still invalidates `PlanCache` correctly, it's just more invalidation than the
//!   minimum — but it is not "exactly once", and this doc says so rather than a comment claiming
//!   otherwise.
//! - a failure partway through a multi-row import leaves the rows written so far committed; there
//!   is no outer rollback. [`super::validate::validate`] runs first, pure and DB-free, and catches
//!   every structural problem a pack can name before any of these per-row transactions opens —
//!   which is what keeps a partial import a rare failure mode, not a routine one.
//!
//! Slugs are unique per kind across every scope, so a pack slug already held by another scope
//! (the space, or another user's personal space) is a conflict, never a separate copy. Every
//! slug is checked up front, before any row is classified or written, so a dry run reports the
//! same conflict the real import would hit.
//!
//! A pack's `path_template`s are imported verbatim and appended to its service's `base_url` path
//! by `http::bind`. A pack exported before that prepending existed (issue #6) may spell the base
//! path out in its templates; importing it doubles the prefix. Re-export such a pack after
//! upgrading.

use crate::model::Scope;
use crate::store::{StoreError, Stores, slug_taken};

use super::Pack;
use super::convert;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{0}")]
    Convert(#[from] super::ConvertError),
    #[error("{0}")]
    Store(String),
}

impl From<StoreError> for ImportError {
    fn from(e: StoreError) -> Self {
        ImportError::Store(e.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportChange {
    Created,
    Updated,
    Unchanged,
}

/// What importing a pack did (or, under `dry_run`, would do) to each definition it names.
#[derive(Debug, Clone, Default)]
pub struct ImportReport {
    pub services: Vec<(String, ImportChange)>,
    pub api_calls: Vec<(String, ImportChange)>,
    pub scripts: Vec<(String, ImportChange)>,
    pub endpoints: Vec<(String, ImportChange)>,
}

impl ImportReport {
    /// `true` iff every row classified as [`ImportChange::Unchanged`] — a re-import of an
    /// already-imported pack should report exactly this.
    pub fn is_idempotent_no_op(&self) -> bool {
        [
            &self.services,
            &self.api_calls,
            &self.scripts,
            &self.endpoints,
        ]
        .into_iter()
        .all(|rows| rows.iter().all(|(_, c)| *c == ImportChange::Unchanged))
    }
}

/// Upserts every definition in `pack` into `scope` — the importer's personal space or the
/// shared space. A slug already in `scope` is updated in place; a slug held by any other scope
/// fails the whole import before anything is written (slugs are globally unique per kind), in
/// dry-run and real mode alike. `dry_run = true`
/// performs every read needed to classify each row as create/update/unchanged, but calls no store
/// write method at all — see the module doc for why that (not a rolled-back transaction) is what
/// makes `--dry-run` write nothing.
pub async fn import(
    stores: &Stores,
    pack: &Pack,
    dry_run: bool,
    scope: Scope,
) -> Result<ImportReport, ImportError> {
    ensure_slugs_free(stores, pack, scope).await?;
    let mut report = ImportReport::default();

    for (slug_str, svc) in &pack.services {
        let slug = convert::parse_slug(slug_str)?;
        let model = convert::service_from_pack(scope, slug.clone(), svc)?;
        let existing = stores.service().get_by_slug(scope, &slug).await?;
        let change = match &existing {
            None => ImportChange::Created,
            Some(row) if row == &model => ImportChange::Unchanged,
            Some(_) => ImportChange::Updated,
        };
        if !dry_run {
            match existing {
                None => stores.service().create(&model).await?,
                Some(_) => stores.service().update(&model).await?,
            }
        }
        report.services.push((slug_str.clone(), change));
    }

    for (slug_str, call) in &pack.api_calls {
        let slug = convert::parse_slug(slug_str)?;
        let service_slug = convert::parse_slug(&call.service)?;
        let model = convert::api_call_from_pack(scope, slug.clone(), service_slug.clone(), call)?;
        let tags = convert::tags_from_pack(&call.tags)?;
        let existing = stores.api_call().get(scope, &service_slug, &slug).await?;
        let change = match &existing {
            None => ImportChange::Created,
            Some(row) if row.api_call == model && row.tags == tags => ImportChange::Unchanged,
            Some(_) => ImportChange::Updated,
        };
        if !dry_run {
            match existing {
                None => stores.api_call().create(&model, &tags).await?,
                Some(_) => stores.api_call().update(&model, &tags).await?,
            }
        }
        report.api_calls.push((slug_str.clone(), change));
    }

    for (slug_str, script) in &pack.scripts {
        let slug = convert::parse_slug(slug_str)?;
        let model = convert::script_from_pack(scope, slug.clone(), script)?;
        let tags = convert::tags_from_pack(&script.tags)?;
        let existing = stores.script().get(scope, &slug).await?;
        let change = match &existing {
            None => ImportChange::Created,
            Some(row) if row.script == model && row.tags == tags => ImportChange::Unchanged,
            Some(_) => ImportChange::Updated,
        };
        if !dry_run {
            match existing {
                None => stores.script().create(&model, &tags).await?,
                Some(_) => stores.script().update(&model, &tags).await?,
            }
        }
        report.scripts.push((slug_str.clone(), change));
    }

    for (slug_str, endpoint) in &pack.endpoints {
        let slug = convert::parse_slug(slug_str)?;
        let model = convert::endpoint_from_pack(scope, slug.clone(), endpoint)?;
        let existing = stores.endpoint().get(scope, &slug).await?;
        let change = match &existing {
            None => ImportChange::Created,
            Some(row) if row == &model => ImportChange::Unchanged,
            Some(_) => ImportChange::Updated,
        };
        if !dry_run {
            match existing {
                None => stores.endpoint().create(&model).await?,
                Some(_) => stores.endpoint().update(&model).await?,
            }
        }
        report.endpoints.push((slug_str.clone(), change));
    }

    Ok(report)
}

/// Refuses the import when any pack slug already lives in a scope other than `scope` — the
/// same `slug_taken` conflict `*Store::create` would raise midway through a real import.
async fn ensure_slugs_free(stores: &Stores, pack: &Pack, scope: Scope) -> Result<(), ImportError> {
    let elsewhere = |held: Option<Scope>| held.is_some_and(|h| h != scope);
    for slug_str in pack.services.keys() {
        let slug = convert::parse_slug(slug_str)?;
        if elsewhere(stores.service().scope_of(&slug).await?) {
            return Err(slug_taken("service", &slug).into());
        }
    }
    for slug_str in pack.api_calls.keys() {
        let slug = convert::parse_slug(slug_str)?;
        if elsewhere(stores.api_call().scope_of(&slug).await?) {
            return Err(slug_taken("api_call", &slug).into());
        }
    }
    for slug_str in pack.scripts.keys() {
        let slug = convert::parse_slug(slug_str)?;
        if elsewhere(stores.script().scope_of(&slug).await?) {
            return Err(slug_taken("script", &slug).into());
        }
    }
    for slug_str in pack.endpoints.keys() {
        let slug = convert::parse_slug(slug_str)?;
        if elsewhere(stores.endpoint().scope_of(&slug).await?) {
            return Err(slug_taken("endpoint", &slug).into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;
    use crate::pack::{PackApiCall, PackEndpoint, PackPagination, PackService};
    use crate::store::test_support::ScratchDb;

    fn service(name: &str) -> PackService {
        PackService {
            base_url: format!("https://{name}.example.com/"),
            origin_allowlist: BTreeSet::from([format!("https://{name}.example.com")]),
            default_headers: BTreeMap::new(),
            timeout_ms: 5_000,
            max_concurrency: 4,
            rate_limit_per_min: None,
            max_response_bytes: 1_000_000,
        }
    }

    fn basic_pack() -> Pack {
        let mut pack = Pack {
            version: super::super::PACK_VERSION,
            services: BTreeMap::from([("svc-import".to_owned(), service("svc-import"))]),
            api_calls: BTreeMap::from([(
                "call-import".to_owned(),
                PackApiCall {
                    service: "svc-import".to_owned(),
                    method: "GET".to_owned(),
                    path_template: "/things".to_owned(),
                    query_fixed: BTreeMap::new(),
                    body_template: None,
                    access: "read".to_owned(),
                    idempotent: true,
                    projection: None,
                    pagination: PackPagination::None,
                    timeout_ms: None,
                    max_response_bytes: None,
                    params: Vec::new(),
                    tags: BTreeSet::from(["expose".to_owned()]),
                    description: Some("Fetch every thing.".to_owned()),
                },
            )]),
            scripts: BTreeMap::new(),
            endpoints: BTreeMap::from([(
                "ep-import".to_owned(),
                PackEndpoint {
                    tag_expr: "has(expose)".to_owned(),
                    write_ceiling: "read".to_owned(),
                    budgets: Default::default(),
                    instructions: None,
                    enabled: true,
                    aliases: BTreeMap::new(),
                    auth_providers: BTreeSet::new(),
                },
            )]),
            tags: BTreeSet::from(["expose".to_owned()]),
        };
        // Keep `validate`'s tag-vocabulary check happy without pulling it into every test here.
        pack.tags = BTreeSet::from(["expose".to_owned()]);
        pack
    }

    #[tokio::test]
    async fn dry_run_classifies_but_writes_nothing() {
        let Some(db) = ScratchDb::create().await.expect("scratch db") else {
            eprintln!("skipping: TEST_DATABASE_URL not set");
            return;
        };
        let stores = db.stores();
        let scope = crate::model::Scope::User(db.create_user().await.unwrap());
        let pack = basic_pack();

        let report = import(&stores, &pack, true, scope).await.unwrap();
        assert_eq!(
            report.services,
            vec![("svc-import".to_owned(), ImportChange::Created)]
        );
        assert_eq!(
            report.api_calls,
            vec![("call-import".to_owned(), ImportChange::Created)]
        );

        assert!(
            stores
                .service()
                .get_by_slug(scope, &"svc-import".parse().unwrap())
                .await
                .unwrap()
                .is_none()
        );

        db.teardown().await.unwrap();
    }

    #[tokio::test]
    async fn a_slug_held_by_another_user_is_a_conflict_even_in_a_dry_run() {
        let Some(db) = ScratchDb::create().await.expect("scratch db") else {
            eprintln!("skipping: TEST_DATABASE_URL not set");
            return;
        };
        let stores = db.stores();
        let alice = crate::model::Scope::User(db.create_user().await.unwrap());
        let bob = crate::model::Scope::User(db.create_user().await.unwrap());
        let pack = basic_pack();
        import(&stores, &pack, false, alice).await.unwrap();

        for dry_run in [true, false] {
            let err = import(&stores, &pack, dry_run, bob).await.unwrap_err();
            assert!(
                err.to_string().contains("already taken"),
                "dry_run={dry_run}: {err}"
            );
        }
        let err = import(&stores, &pack, true, crate::model::Scope::Space)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("already taken"), "{err}");
        assert!(
            stores
                .service()
                .get_by_slug(bob, &"svc-import".parse().unwrap())
                .await
                .unwrap()
                .is_none(),
            "nothing was written for bob"
        );

        db.teardown().await.unwrap();
    }

    #[tokio::test]
    async fn a_real_import_is_idempotent() {
        let Some(db) = ScratchDb::create().await.expect("scratch db") else {
            eprintln!("skipping: TEST_DATABASE_URL not set");
            return;
        };
        let stores = db.stores();
        let scope = crate::model::Scope::User(db.create_user().await.unwrap());
        let pack = basic_pack();

        let first = import(&stores, &pack, false, scope).await.unwrap();
        assert!(!first.is_idempotent_no_op());

        let second = import(&stores, &pack, false, scope).await.unwrap();
        assert!(
            second.is_idempotent_no_op(),
            "re-import must classify everything Unchanged"
        );

        db.teardown().await.unwrap();
    }
}
