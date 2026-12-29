//! Importing a pack into the shared space proposes drafts, never live rows (roadmap 2c: every
//! surface that changes the space creates pending versions; an approver approves them in the
//! UI). Each object is classified against its current head — the pending version if there is
//! one, else the approved one — and every changed object becomes one change of a single
//! [`versioning::propose`] call. An instance keeps the authorization a human bound to it (I5),
//! and an authorized instance's origin cannot be moved by a pack, exactly like a personal import.

use std::collections::BTreeMap;

use uuid::Uuid;

use crate::model::{ObjectKind, Origin, Scope, Slug};
use crate::store::Stores;
use crate::versioning::content::{Content, InstanceContent, ServiceContent, same_content};
use crate::versioning::{self, DraftChange, ObjectVersions};

use super::convert;
use super::import::{ImportChange, ImportError, ImportReport};
use super::{Pack, PackService};

fn classify(
    kind: ObjectKind,
    head: Option<&serde_json::Value>,
    new: &serde_json::Value,
) -> ImportChange {
    match head {
        None => ImportChange::Created,
        Some(h) if same_content(kind, h, new) => ImportChange::Unchanged,
        Some(_) => ImportChange::Updated,
    }
}

fn head_value(o: Option<&ObjectVersions>) -> Option<&serde_json::Value> {
    o.and_then(ObjectVersions::head).map(|v| &v.content)
}

fn store(e: impl ToString) -> ImportError {
    ImportError::Store(e.to_string())
}

fn origin_of(svc: &PackService) -> Option<Origin> {
    convert::parse_url(&svc.base_url)
        .ok()
        .and_then(|u| Origin::of(&u).ok())
}

pub(super) async fn import_space(
    stores: &Stores,
    pack: &Pack,
    dry_run: bool,
    author: Option<Uuid>,
) -> Result<ImportReport, ImportError> {
    let mut report = ImportReport {
        drafts: true,
        ..Default::default()
    };
    let heads_svc = versioning::objects(stores, ObjectKind::Service).await?;
    let heads_inst = versioning::objects(stores, ObjectKind::Instance).await?;
    let heads_script = versioning::objects(stores, ObjectKind::Script).await?;
    let heads_cmd = versioning::objects(stores, ObjectKind::Command).await?;
    let heads_ep = versioning::objects(stores, ObjectKind::Endpoint).await?;
    let heads_skill = versioning::objects(stores, ObjectKind::Skill).await?;
    let heads_agent = versioning::objects(stores, ObjectKind::Agent).await?;

    // Services, with the pack's api_calls merged into their member maps.
    let mut services: BTreeMap<Slug, ServiceContent> = BTreeMap::new();
    for (slug_str, svc) in &pack.services {
        let slug = convert::parse_slug(slug_str)?;
        let mut content = match heads_svc.get(&slug).map(ObjectVersions::head_content) {
            Some(Ok(Some(Content::Service(c)))) => c,
            _ => ServiceContent {
                service: svc.clone(),
                api_calls: BTreeMap::new(),
            },
        };
        content.service = svc.clone();
        services.insert(slug, content);
    }
    for (slug_str, call) in &pack.api_calls {
        let service = convert::parse_slug(&call.service)?;
        if !services.contains_key(&service) {
            match heads_svc.get(&service).map(ObjectVersions::head_content) {
                Some(Ok(Some(Content::Service(c)))) => {
                    services.insert(service.clone(), c);
                }
                _ => {
                    return Err(store(format!(
                        "api_call {slug_str:?}: service {:?} is not in the pack or the space",
                        call.service
                    )));
                }
            }
        }
        let content = services.get_mut(&service).ok_or(ImportError::Store(
            "service vanished while importing".to_owned(),
        ))?;
        let previous = content.api_calls.insert(slug_str.clone(), call.clone());
        let change = match previous {
            None => ImportChange::Created,
            Some(p) if &p == call => ImportChange::Unchanged,
            Some(_) => ImportChange::Updated,
        };
        report.api_calls.push((slug_str.clone(), change));
    }

    let mut changes = Vec::new();
    for (slug, content) in services {
        let new = Content::Service(content);
        let value = new.to_value().map_err(store)?;
        let head = heads_svc.get(&slug);
        let change = classify(ObjectKind::Service, head_value(head), &value);
        if pack.services.contains_key(slug.as_str()) {
            ensure_origin_kept(stores, &heads_inst, &slug, head, &value).await?;
            report.services.push((slug.as_str().to_owned(), change));
        }
        if change != ImportChange::Unchanged {
            changes.push(DraftChange::upsert(slug, new));
        }
    }

    for (slug_str, instance) in &pack.instances {
        let slug = convert::parse_slug(slug_str)?;
        let default_origin = match pack.services.get(&instance.service) {
            Some(svc) => origin_of(svc),
            None => match heads_svc
                .get(&convert::parse_slug(&instance.service)?)
                .map(ObjectVersions::head_content)
            {
                Some(Ok(Some(Content::Service(c)))) => origin_of(&c.service),
                _ => None,
            },
        }
        .ok_or_else(|| {
            store(format!(
                "instance {slug_str:?}: service {:?} is not in the pack or the space",
                instance.service
            ))
        })?;
        let model =
            convert::instance_from_pack(Scope::Space, slug.clone(), instance, &default_origin)?;
        let mut content = InstanceContent::from_model(&model)
            .ok_or_else(|| store(format!("instance {slug_str:?} needs a service")))?;
        let head = heads_inst.get(&slug);
        if let Some(Ok(Some(Content::Instance(old)))) = head.map(ObjectVersions::head_content) {
            // Never touch a credential binding a human made (I5).
            if old.authorization.is_some()
                && (old.service != content.service || old.bound_origin != content.bound_origin)
            {
                return Err(store(format!(
                    "instance {slug_str:?} has an authorization bound to {}; a pack cannot \
                     change its service or origin — unbind it first",
                    old.bound_origin
                )));
            }
            content.authorization = old.authorization;
            content.scopes = old.scopes;
            content.audience = old.audience;
        }
        push(
            &mut changes,
            &mut report.instances,
            slug,
            Content::Instance(content),
            head,
        )?;
    }
    // Commands before the scripts and endpoints naming them (Fáze 4).
    for (slug_str, command) in &pack.commands {
        let slug = convert::parse_slug(slug_str)?;
        let head = heads_cmd.get(&slug);
        push(
            &mut changes,
            &mut report.commands,
            slug,
            Content::Command(command.clone()),
            head,
        )?;
    }
    // Skills and agents (Fáze 7); the change set's dependency order materializes them.
    for (slug_str, skill) in &pack.skills {
        let slug = convert::parse_slug(slug_str)?;
        let head = heads_skill.get(&slug);
        push(
            &mut changes,
            &mut report.skills,
            slug,
            Content::Skill(skill.clone()),
            head,
        )?;
    }
    for (slug_str, agent) in &pack.agents {
        let slug = convert::parse_slug(slug_str)?;
        let head = heads_agent.get(&slug);
        push(
            &mut changes,
            &mut report.agents,
            slug,
            Content::Agent(agent.clone()),
            head,
        )?;
    }
    for (slug_str, script) in &pack.scripts {
        let slug = convert::parse_slug(slug_str)?;
        let head = heads_script.get(&slug);
        push(
            &mut changes,
            &mut report.scripts,
            slug,
            Content::Script(script.clone()),
            head,
        )?;
    }
    for (slug_str, endpoint) in &pack.endpoints {
        let slug = convert::parse_slug(slug_str)?;
        let head = heads_ep.get(&slug);
        push(
            &mut changes,
            &mut report.endpoints,
            slug,
            Content::Endpoint(endpoint.clone()),
            head,
        )?;
    }

    if !dry_run && !changes.is_empty() {
        versioning::propose(stores, author, changes)
            .await
            .map_err(store)?;
    }
    Ok(report)
}

fn push(
    changes: &mut Vec<DraftChange>,
    rows: &mut Vec<(String, ImportChange)>,
    slug: Slug,
    content: Content,
    head: Option<&ObjectVersions>,
) -> Result<(), ImportError> {
    let value = content.to_value().map_err(store)?;
    let change = classify(content.kind(), head_value(head), &value);
    rows.push((slug.as_str().to_owned(), change));
    if change != ImportChange::Unchanged {
        changes.push(DraftChange::upsert(slug, content));
    }
    Ok(())
}

/// A pack cannot move the origin of a service an authorized instance is bound over (I5) — a
/// space instance (as drafted) or anyone's live one.
async fn ensure_origin_kept(
    stores: &Stores,
    instances: &BTreeMap<Slug, ObjectVersions>,
    slug: &Slug,
    head: Option<&ObjectVersions>,
    new: &serde_json::Value,
) -> Result<(), ImportError> {
    let old_origin = match head.map(ObjectVersions::head_content) {
        Some(Ok(Some(Content::Service(c)))) => origin_of(&c.service),
        _ => return Ok(()),
    };
    let new_origin = serde_json::from_value::<ServiceContent>(new.clone())
        .ok()
        .and_then(|c| origin_of(&c.service));
    if old_origin == new_origin {
        return Ok(());
    }
    let drafted = instances.values().any(|o| {
        matches!(o.head_content(), Ok(Some(Content::Instance(i)))
            if i.service == slug.as_str() && i.authorization.is_some())
    });
    if drafted || stores.instance().authorized_over_service(slug).await? > 0 {
        return Err(store(format!(
            "service {:?}: an instance with an authorization is bound to its origin; a pack \
             cannot change that origin — unbind it first",
            slug.as_str()
        )));
    }
    Ok(())
}
