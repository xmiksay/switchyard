//! What a draft run may do with each instance of its plan (roadmap 2c, approvals.md): decided
//! here by `server::api::test_run` when it plans a draft, enforced by `runtime::dispatch` before
//! any credential is minted or any request sent.

use std::collections::BTreeMap;

use serde::Serialize;
use uuid::Uuid;

use crate::model::{Access, ObjectKind, Scope, Slug};
use crate::store::{Conn, StoreError, Stores};

use super::EndpointPlan;

/// Why a draft may not use an instance at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftRefusal {
    /// The instance (its service, authorization or that authorization's app) is not approved and
    /// its authorization acts as an application (`app`, space `token`): only an approver or
    /// admin may run that (O2).
    UnapprovedApplication,
    /// Its authorization (or that authorization's external app) has never been approved: a
    /// pending authorization is never minted.
    UnapprovedAuthorization,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftInstance {
    /// Approved and unchanged: called as the author would call it (B1) — up to `max_access`,
    /// `None` meaning not at all.
    Approved {
        max_access: Option<Access>,
    },
    /// Not approved, but it runs on the author's own token (`delegated`) or none at all — or the
    /// author is an approver/admin (O2).
    Unapproved,
    Refused(DraftRefusal),
}

/// What a draft may do with a nested endpoint or an endpoint its scripts call (roadmap 2d, B1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftEndpoint {
    /// Approved and unchanged: callable as the author could call it.
    Approved { callable: bool },
    /// Part of the draft's change set: the author's draft, classified like the rest.
    Unapproved,
}

/// The draft half of a plan.
#[derive(Debug, Clone)]
pub struct DraftPlanInfo {
    /// The pending version whose state layer the run reads through and writes to (T9).
    pub layer: Uuid,
    pub instances: BTreeMap<Slug, DraftInstance>,
    pub endpoints: BTreeMap<Slug, DraftEndpoint>,
}

/// `"<kind>:<slug>"` -> the version id each space object of `plan` was materialized from — the
/// approved ones, or inside a draft's transaction the pending ones (`runs.versions`).
pub async fn plan_versions<C: Conn>(
    stores: &Stores<C>,
    plan: &EndpointPlan,
) -> Result<BTreeMap<String, Uuid>, StoreError> {
    let mut out = BTreeMap::new();
    if plan.scope != Scope::Space {
        return Ok(out);
    }
    let versions = stores.version();
    let mut add = async |kind: ObjectKind, slug: &Slug| -> Result<(), StoreError> {
        if let Some(id) = versions.live_version_id(kind, slug).await? {
            out.insert(format!("{kind}:{}", slug.as_str()), id);
        }
        Ok(())
    };
    if let Some(endpoint) = plan.endpoint_slug() {
        add(ObjectKind::Endpoint, endpoint).await?;
    }
    for (slug, instance) in &plan.instances {
        add(ObjectKind::Instance, slug).await?;
        add(ObjectKind::Service, &instance.service.slug).await?;
        if let Some(a) = instance.auth.authorization() {
            add(ObjectKind::Authorization, a).await?;
        }
    }
    for slug in plan.scripts.keys() {
        add(ObjectKind::Script, slug).await?;
    }
    Ok(out)
}
