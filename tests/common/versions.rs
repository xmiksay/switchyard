//! Space objects in tests: the space changes only through drafts and an approval (roadmap 2c),
//! so these helpers propose and approve in one go, as an approver would in the UI.

use std::collections::BTreeSet;

use anyhow::{Context, Result, anyhow};
use switchyard::authz::Approver;
use switchyard::model::{
    ApiCall, Authorization, EndpointDef, ExternalApp, Instance, Origin, Scope, ScriptDef, Service,
    Slug, Tag,
};
use switchyard::store::Stores;
use switchyard::versioning::content::Content;
use switchyard::versioning::{self, DraftChange};
use uuid::Uuid;

/// Approves every open change set as `approver` (no four-eyes).
pub async fn approve_all(stores: &Stores, approver: Uuid) -> Result<()> {
    for set in versioning::change_sets(stores).await? {
        let any = set
            .entries
            .first()
            .context("an empty change set")?
            .pending
            .id;
        versioning::approve(
            stores,
            &Approver::for_tests(approver),
            any,
            &set.hash,
            false,
        )
        .await
        .map_err(|e| anyhow!("approving: {e}"))?;
    }
    Ok(())
}

/// Proposes `changes` as `author`.
pub async fn propose(stores: &Stores, author: Uuid, changes: Vec<DraftChange>) -> Result<()> {
    versioning::propose(stores, Some(author), changes)
        .await
        .map_err(|e| anyhow!("proposing: {e}"))?;
    Ok(())
}

/// Proposes `changes` and approves everything that is pending, both as `user`.
pub async fn put(stores: &Stores, user: Uuid, changes: Vec<DraftChange>) -> Result<()> {
    propose(stores, user, changes).await?;
    approve_all(stores, user).await
}

pub fn service(service: &Service, calls: &[(ApiCall, BTreeSet<Tag>)]) -> DraftChange {
    DraftChange::upsert(service.slug.clone(), Content::service(service, calls))
}

pub fn instance(i: &Instance) -> DraftChange {
    DraftChange::upsert(
        i.slug.clone(),
        Content::instance(i).expect("an instance with a service"),
    )
}

pub fn script(s: &ScriptDef) -> DraftChange {
    DraftChange::upsert(s.slug.clone(), Content::script(s, &BTreeSet::new()))
}

pub fn command(c: &switchyard::model::CommandDef) -> DraftChange {
    DraftChange::upsert(c.slug.clone(), Content::command(c))
}

pub fn endpoint(e: &EndpointDef) -> DraftChange {
    DraftChange::upsert(e.slug.clone(), Content::endpoint(e))
}

pub fn authorization(a: &Authorization) -> DraftChange {
    DraftChange::Upsert {
        plugin: None,
        slug: a.slug.clone(),
        content: Box::new(Content::authorization(a)),
        secret: a.credential.clone(),
        expires_at: a.expires_at,
    }
}

pub fn external_app(app: &ExternalApp) -> DraftChange {
    DraftChange::Upsert {
        plugin: None,
        slug: app.slug.clone(),
        content: Box::new(Content::external_app(app)),
        secret: app.client_secret.clone(),
        expires_at: None,
    }
}

/// The authorization-less space instance `<service>-inst` over `service`.
pub fn instance_over(service: &Service) -> Result<Instance> {
    Ok(Instance {
        scope: Scope::Space,
        slug: format!("{}-inst", service.slug.as_str())
            .parse::<Slug>()
            .context("instance slug")?,
        service_slug: Some(service.slug.clone()),
        authorization: None,
        scopes: Vec::new(),
        audience: None,
        bound_origin: Origin::of(&service.base_url).context("service origin")?,
    })
}

pub fn skill(slug: &str, spec: &switchyard::agent::SkillSpec) -> DraftChange {
    DraftChange::upsert(
        slug.parse().expect("skill slug"),
        Content::Skill(spec.clone()),
    )
}

pub fn agent(slug: &str, spec: &switchyard::agent::AgentSpec) -> DraftChange {
    DraftChange::upsert(
        slug.parse().expect("agent slug"),
        Content::Agent(spec.clone()),
    )
}
