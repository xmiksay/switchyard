//! Imports a validated [`Pack`] into the database. Into a personal space: upsert by slug, last
//! write wins (personal objects have no versions). Into the shared space: drafts only
//! (`import_space`, roadmap 2c) — the approver approves them in the UI. Writes happen in FK dependency
//! order — services, api_calls, instances, scripts, endpoints — because each step's upsert
//! resolves the previous steps' rows by slug (a script's manifest needs its instances already
//! committed, ...). A pack carries no authorization (see `pack`'s own module doc): a new instance
//! is created as `none`, and re-importing over an existing one keeps the authorization a human
//! wired up — import never touches a credential binding (I5), and refuses outright to move an
//! authorized instance to another service or origin, or to change the origin of a service such an
//! instance is bound over ([`ensure_bindings_kept`]). Child rows (params, tag membership,
//! `script_instances`, `endpoint_items`, `endpoint_aliases`) are never patched incrementally: every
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

use uuid::Uuid;

use crate::model::{Instance, Origin, Scope};
use crate::store::{PERSONAL_COMMANDS_NEED_RUNNER, StoreError, Stores, slug_taken};

use super::Pack;
use super::convert;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{0}")]
    Convert(#[from] super::ConvertError),
    #[error("{0}")]
    Store(String),
    /// Commands run on the server and exist only in the space (Rozhodnutí 4), in packs too.
    #[error("{PERSONAL_COMMANDS_NEED_RUNNER}: a personal command needs a runner (roadmap Fáze 6)")]
    PersonalCommands,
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
    /// The import proposed pending versions (the space) instead of writing live rows.
    pub drafts: bool,
    pub services: Vec<(String, ImportChange)>,
    pub api_calls: Vec<(String, ImportChange)>,
    pub instances: Vec<(String, ImportChange)>,
    pub scripts: Vec<(String, ImportChange)>,
    pub commands: Vec<(String, ImportChange)>,
    pub endpoints: Vec<(String, ImportChange)>,
}

impl ImportReport {
    /// `true` iff every row classified as [`ImportChange::Unchanged`] — a re-import of an
    /// already-imported pack should report exactly this.
    pub fn is_idempotent_no_op(&self) -> bool {
        [
            &self.services,
            &self.api_calls,
            &self.instances,
            &self.scripts,
            &self.commands,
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
///
/// Into the space the result is a set of drafts authored by `author` (`None`: the CLI).
pub async fn import(
    stores: &Stores,
    pack: &Pack,
    dry_run: bool,
    scope: Scope,
    author: Option<Uuid>,
) -> Result<ImportReport, ImportError> {
    if !scope.is_space() && super::command::uses_commands(pack) {
        return Err(ImportError::PersonalCommands);
    }
    ensure_slugs_free(stores, pack, scope).await?;
    if scope.is_space() {
        return super::import_space::import_space(stores, pack, dry_run, author).await;
    }
    ensure_bindings_kept(stores, pack, scope).await?;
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

    for (slug_str, instance) in &pack.instances {
        let slug = convert::parse_slug(slug_str)?;
        let mut model = instance_model(stores, pack, scope, slug_str, instance).await?;
        let existing = stores.instance().get(scope, &slug).await?;
        if let Some(row) = &existing {
            // Never touch a credential binding a human made (I5).
            model.authorization = row.authorization.clone();
            model.scopes = row.scopes.clone();
            model.audience = row.audience.clone();
        }
        let change = match &existing {
            None => ImportChange::Created,
            Some(row) if row == &model => ImportChange::Unchanged,
            Some(_) => ImportChange::Updated,
        };
        if !dry_run {
            match existing {
                None => stores.instance().create(&model).await?,
                Some(_) => stores.instance().update(&model).await?,
            }
        }
        report.instances.push((slug_str.clone(), change));
    }

    // Scripts and endpoints in dependency order: an endpoint after what it nests and lists, a
    // script after the endpoints it calls (roadmap 2d).
    let order = super::validate::definition_order(pack).map_err(|cycle| {
        ImportError::Store(format!("references form a cycle: {}", cycle.join(" → ")))
    })?;
    for key in order {
        match key.split_once(':') {
            Some(("script", slug_str)) => {
                if let Some(script) = pack.scripts.get(slug_str) {
                    let change = import_script(stores, scope, slug_str, script, dry_run).await?;
                    report.scripts.push((slug_str.to_owned(), change));
                }
            }
            Some(("endpoint", slug_str)) => {
                if let Some(endpoint) = pack.endpoints.get(slug_str) {
                    let change =
                        import_endpoint(stores, scope, slug_str, endpoint, dry_run).await?;
                    report.endpoints.push((slug_str.to_owned(), change));
                }
            }
            _ => {}
        }
    }
    report.scripts.sort_by(|a, b| a.0.cmp(&b.0));
    report.endpoints.sort_by(|a, b| a.0.cmp(&b.0));

    Ok(report)
}

async fn import_script(
    stores: &Stores,
    scope: Scope,
    slug_str: &str,
    script: &super::PackScript,
    dry_run: bool,
) -> Result<ImportChange, ImportError> {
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
    Ok(change)
}

async fn import_endpoint(
    stores: &Stores,
    scope: Scope,
    slug_str: &str,
    endpoint: &super::PackEndpoint,
    dry_run: bool,
) -> Result<ImportChange, ImportError> {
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
    Ok(change)
}

/// The instance a pack entry describes, its origin defaulting to its service's (the pack's
/// version of the service when the pack carries it, else the one already in `scope`).
async fn instance_model(
    stores: &Stores,
    pack: &Pack,
    scope: Scope,
    slug_str: &str,
    instance: &super::PackInstance,
) -> Result<Instance, ImportError> {
    let slug = convert::parse_slug(slug_str)?;
    let service_slug = convert::parse_slug(&instance.service)?;
    let default_origin = match pack.services.get(&instance.service) {
        Some(svc) => convert::parse_url(&svc.base_url)
            .ok()
            .and_then(|u| Origin::of(&u).ok()),
        None => stores
            .service()
            .get_by_slug(scope, &service_slug)
            .await?
            .and_then(|svc| Origin::of(&svc.base_url).ok()),
    }
    .ok_or_else(|| {
        ImportError::Store(format!(
            "instance {slug_str:?}: service {:?} is not in the pack or in this scope",
            instance.service
        ))
    })?;
    Ok(convert::instance_from_pack(
        scope,
        slug,
        instance,
        &default_origin,
    )?)
}

/// I5: the instance↔origin binding of an instance with an authorization is a human's decision,
/// so a pack may neither move such an instance to another service or origin nor change the origin
/// of a service one is bound over (in any scope — a space service backs personal instances too).
/// Checked up front, so a dry run reports the same refusal.
async fn ensure_bindings_kept(
    stores: &Stores,
    pack: &Pack,
    scope: Scope,
) -> Result<(), ImportError> {
    for (slug_str, instance) in &pack.instances {
        let slug = convert::parse_slug(slug_str)?;
        let Some(row) = stores.instance().get(scope, &slug).await? else {
            continue;
        };
        if row.authorization.is_none() {
            continue;
        }
        let model = instance_model(stores, pack, scope, slug_str, instance).await?;
        if model.service_slug != row.service_slug || model.bound_origin != row.bound_origin {
            return Err(ImportError::Store(format!(
                "instance {slug_str:?} has an authorization bound to {}; a pack cannot change \
                 its service or origin — unbind it first",
                row.bound_origin
            )));
        }
    }
    for (slug_str, svc) in &pack.services {
        let slug = convert::parse_slug(slug_str)?;
        let Some(row) = stores.service().get_by_slug(scope, &slug).await? else {
            continue;
        };
        let new_origin = convert::parse_url(&svc.base_url)
            .ok()
            .and_then(|u| Origin::of(&u).ok());
        if new_origin == Origin::of(&row.base_url).ok() {
            continue;
        }
        if stores.instance().authorized_over_service(&slug).await? > 0 {
            return Err(ImportError::Store(format!(
                "service {slug_str:?}: an instance with an authorization is bound to its origin; \
                 a pack cannot change that origin — unbind it first"
            )));
        }
    }
    Ok(())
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
    for slug_str in pack.instances.keys() {
        let slug = convert::parse_slug(slug_str)?;
        if elsewhere(stores.instance().scope_of(&slug).await?) {
            return Err(slug_taken("instance", &slug).into());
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
#[path = "import_tests.rs"]
mod tests;
