//! Draft runs (roadmap 2c, approvals.md): a test run through a space endpoint that has — or whose
//! tested api_call or script has — a pending version runs that draft, never production.
//!
//! - Only the **author of the current pending version** runs it, with their own rights.
//! - The plan is built over the change set(s) involved, materialized into a rolled-back
//!   transaction (`versioning::draft_plans`); nothing of the draft is ever committed.
//! - Every instance of the plan is classified ([`DraftInstance`]) and `runtime::dispatch`
//!   enforces it before minting anything: an instance that differs from the approved state (it,
//!   its service, its authorization or that authorization's external app) runs only on
//!   `delegated` / `none` — or on an application authorization when the author is an `approver`
//!   / `admin` (R2c/O2); a never-approved authorization or external app is never used; an approved
//!   space instance is called as the author would call it (§4/B1).

use std::collections::{BTreeMap, BTreeSet};

use uuid::Uuid;

use crate::authz;
use crate::model::{Access, DraftLayer, ObjectKey, ObjectKind, Scope, Slug, VersionRecord};
use crate::resolve::EndpointPlan;
use crate::resolve::draft::{DraftEndpoint, DraftInstance, DraftPlanInfo, DraftRefusal};
use crate::resolve::plan::{PlannedAuth, ToolTarget};
use crate::server::state::AppState;
use crate::versioning::{self, ChangeKind, ObjectVersions};

use super::drafts;
use super::{ApiError, Caller};

/// What a test run names.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Target<'a> {
    ApiCall(&'a Slug),
    Script(&'a Slug),
}

async fn target_versions(state: &AppState, target: Target<'_>) -> Result<ObjectVersions, ApiError> {
    match target {
        Target::Script(s) => drafts::object(state, ObjectKind::Script, s).await,
        Target::ApiCall(c) => Ok(drafts::service_of_api_call(state, c.as_str())
            .await?
            .map(|(_, o, _)| o)
            .unwrap_or_default()),
    }
}

/// The draft plan for testing `target` through space endpoint `endpoint`, or `None` when
/// nothing involved is pending (a production test run).
pub(crate) async fn draft_plan(
    state: &AppState,
    caller: &Caller,
    endpoint: &Slug,
    target: Target<'_>,
) -> Result<Option<EndpointPlan>, ApiError> {
    let ep = drafts::object(state, ObjectKind::Endpoint, endpoint).await?;
    let tgt = target_versions(state, target).await?;
    let Some(current) = tgt.pending.as_ref().or(ep.pending.as_ref()) else {
        return Ok(None);
    };
    authz::can_run_draft(&caller.principal, current.author).map_err(|_| {
        ApiError::Forbidden(
            "a draft runs only for the author of its current pending version".into(),
        )
    })?;
    let layer = layer_of(current);
    let stores = state.stores();
    let pending: Vec<Uuid> = [&tgt.pending, &ep.pending]
        .into_iter()
        .flatten()
        .map(|v| v.id)
        .collect();
    let (versions, changes) = set_entries(state, pending).await?;

    let mut plans = versioning::draft_plans(&stores, &versions, std::slice::from_ref(endpoint))
        .await
        .map_err(ApiError::from_store)?
        .map_err(|e| ApiError::Validation(vec![e]))?;
    let mut plan = plans
        .remove(endpoint)
        .ok_or_else(|| ApiError::NotFound(format!("endpoint {:?} not found", endpoint.as_str())))?
        .map_err(ApiError::BadRequest)?;

    let containing = approved_containers(state).await?;
    mark_draft(&mut plan, caller, &changes, &containing, layer);
    Ok(Some(plan))
}

/// The draft package plan of a space script (roadmap Fáze 3: a hook delivery replayed against
/// the draft) or command (Fáze 4: its test run), or `None` when it has no pending version. Same
/// rules as [`draft_plan`]: its author only, everything classified, the version's state layer.
pub(crate) async fn draft_package_plan(
    state: &AppState,
    caller: &Caller,
    item: &crate::model::EndpointItem,
) -> Result<Option<EndpointPlan>, ApiError> {
    let (kind, slug) = match item {
        crate::model::EndpointItem::Command(s) => (ObjectKind::Command, s),
        crate::model::EndpointItem::Script(s)
        | crate::model::EndpointItem::Instance(s)
        | crate::model::EndpointItem::Endpoint(s)
        | crate::model::EndpointItem::Skill(s) => (ObjectKind::Script, s),
    };
    let tgt = drafts::object(state, kind, slug).await?;
    let Some(current) = tgt.pending.as_ref() else {
        return Ok(None);
    };
    authz::can_run_draft(&caller.principal, current.author).map_err(|_| {
        ApiError::Forbidden(
            "a draft runs only for the author of its current pending version".into(),
        )
    })?;
    let (versions, changes) = set_entries(state, vec![current.id]).await?;
    let mut plan = versioning::draft_package(&state.stores(), &versions, item)
        .await
        .map_err(ApiError::from_store)?
        .map_err(|e| ApiError::Validation(vec![e]))?
        .map_err(ApiError::BadRequest)?;
    let containing = approved_containers(state).await?;
    let layer = layer_of(current);
    mark_draft(&mut plan, caller, &changes, &containing, layer);
    Ok(Some(plan))
}

/// Every version of the change sets holding `pending`, and how each changes its object.
pub(super) async fn set_entries(
    state: &AppState,
    pending: Vec<Uuid>,
) -> Result<(Vec<VersionRecord>, BTreeMap<ObjectKey, ChangeKind>), ApiError> {
    let stores = state.stores();
    let mut entries: BTreeMap<Uuid, (VersionRecord, ChangeKind)> = BTreeMap::new();
    for id in pending {
        if let Some(set) = versioning::load_set(&stores, id)
            .await
            .map_err(ApiError::from_store)?
        {
            for e in set.entries {
                entries.insert(e.pending.id, (e.pending, e.change));
            }
        }
    }
    let versions = entries.values().map(|(v, _)| v.clone()).collect();
    let changes = entries.values().map(|(v, c)| (v.key(), *c)).collect();
    Ok((versions, changes))
}

/// The state layer a draft run of `current` uses: its id and the author it runs for — whom
/// every state operation of the run re-checks (issue #84).
pub(super) fn layer_of(current: &VersionRecord) -> DraftLayer {
    DraftLayer {
        version: current.id,
        author: current.author,
    }
}

/// Classifies every instance and endpoint `plan` reaches — and, recursively, those of the
/// endpoints it reaches, all under the one state layer of the draft (roadmap 2d).
pub(super) fn mark_draft(
    plan: &mut EndpointPlan,
    caller: &Caller,
    changes: &BTreeMap<ObjectKey, ChangeKind>,
    containing: &[Container],
    layer: DraftLayer,
) {
    let mut instances = BTreeMap::new();
    for (slug, planned) in &plan.instances {
        let decision = classify(caller, changes, containing, slug, planned);
        instances.insert(slug.clone(), decision);
    }
    let mut endpoints = BTreeMap::new();
    for (slug, nested) in plan.nested.iter_mut() {
        // B in the set is the author's draft, classified like the rest; an approved, unchanged
        // B is called as its author could (§4/B1).
        let decision = if changes.contains_key(&(ObjectKind::Endpoint, slug.clone())) {
            DraftEndpoint::Unapproved
        } else {
            let target = authz::EndpointRef {
                slug,
                scope: &nested.scope,
            };
            DraftEndpoint::Approved {
                callable: authz::check(&caller.principal, target, "", authz::Verb::Call).is_ok(),
            }
        };
        endpoints.insert(slug.clone(), decision);
        mark_draft(
            std::sync::Arc::make_mut(nested),
            caller,
            changes,
            containing,
            layer,
        );
    }
    let mut commands = BTreeMap::new();
    for (slug, command) in &plan.commands {
        let decision = super::draft_command::classify(caller, changes, containing, slug, command);
        commands.insert(slug.clone(), decision);
    }
    for package in plan.command_plans.values_mut() {
        mark_draft(
            std::sync::Arc::make_mut(package),
            caller,
            changes,
            containing,
            layer,
        );
    }
    plan.draft = Some(DraftPlanInfo {
        layer,
        instances,
        endpoints,
        commands,
    });
}

/// An approved space endpoint as a draft sees it: what it exposes, under which ceiling.
pub(crate) struct Container {
    pub endpoint: Slug,
    pub ceiling: Access,
    /// The instances it exposes as tools.
    pub instances: BTreeSet<Slug>,
    /// The commands it exposes as tools (Fáze 4).
    pub commands: BTreeSet<Slug>,
}

pub(crate) fn differs(
    changes: &BTreeMap<ObjectKey, ChangeKind>,
    kind: ObjectKind,
    slug: &Slug,
) -> bool {
    matches!(
        changes.get(&(kind, slug.clone())),
        Some(ChangeKind::Created | ChangeKind::Modified | ChangeKind::Deleted)
    )
}

fn classify(
    caller: &Caller,
    changes: &BTreeMap<ObjectKey, ChangeKind>,
    containing: &[Container],
    slug: &Slug,
    planned: &crate::resolve::plan::PlannedInstance,
) -> DraftInstance {
    let p = &caller.principal;
    // The instance's whole credential closure: its authorization and that authorization's app.
    let auth = planned.auth.authorization();
    let app = match &planned.auth {
        PlannedAuth::App { app, .. } => Some(app),
        _ => None,
    };
    let created =
        |kind, slug: &Slug| changes.get(&(kind, slug.clone())) == Some(&ChangeKind::Created);
    if auth.is_some_and(|a| created(ObjectKind::Authorization, a))
        || app.is_some_and(|a| created(ObjectKind::ExternalApp, a))
    {
        return DraftInstance::Refused(DraftRefusal::UnapprovedAuthorization);
    }
    let unapproved = differs(changes, ObjectKind::Instance, slug)
        || differs(changes, ObjectKind::Service, &planned.service.slug)
        || auth.is_some_and(|a| differs(changes, ObjectKind::Authorization, a))
        || app.is_some_and(|a| differs(changes, ObjectKind::ExternalApp, a));
    if unapproved {
        let application = matches!(
            planned.auth,
            PlannedAuth::App { .. } | PlannedAuth::Token { .. }
        );
        // R2c/O2 (decided in 2c): the runner's role is enough, whoever edited this instance in the
        // set — an approver/admin could approve the set anyway.
        if application && !authz::may_run_unapproved_application(p) {
            return DraftInstance::Refused(DraftRefusal::UnapprovedApplication);
        }
        return DraftInstance::Unapproved;
    }
    let listed: Vec<(Slug, Access)> = containing
        .iter()
        .filter(|c| c.instances.contains(slug))
        .map(|c| (c.endpoint.clone(), c.ceiling))
        .collect();
    DraftInstance::Approved {
        max_access: authz::draft_call(p, &listed),
    }
}

/// Every approved space endpoint with its write ceiling and the instances it exposes as tools.
///
/// Not `plan.instances`: that also holds instances reachable only through a listed script's
/// manifest (definer rights, design §9). Through production the caller runs only that script's
/// fixed logic, so counting them would let a draft call such an instance directly (§4/B1).
pub(super) async fn approved_containers(state: &AppState) -> Result<Vec<Container>, ApiError> {
    let stores = state.stores();
    let mut out = Vec::new();
    for ep in stores
        .endpoint()
        .list_all(Scope::Space)
        .await
        .map_err(ApiError::from_store)?
    {
        // An endpoint that does not plan offers nothing to call through.
        if let Ok(plan) = state
            .plans
            .get_or_build(&stores, Scope::Space, &ep.slug)
            .await
        {
            out.push(Container {
                endpoint: ep.slug.clone(),
                ceiling: plan.write_ceiling,
                instances: plan
                    .tools
                    .iter()
                    .filter_map(|t| match &t.target {
                        ToolTarget::Method { instance, .. } => Some(instance.clone()),
                        _ => None,
                    })
                    .collect(),
                commands: plan.commands.keys().cloned().collect(),
            });
        }
    }
    Ok(out)
}
