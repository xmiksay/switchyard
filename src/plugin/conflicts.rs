//! Collisions of a plugin with what exists (docs/plugins.md): every slug the plugin needs, held by
//! the space, a personal space, another plugin or a pending draft of any of them, is a conflict.
//! Found all at once, before anything is written.

use std::collections::{BTreeMap, BTreeSet};

use uuid::Uuid;

use crate::model::{ObjectKind, Scope, Slug};
use crate::store::{Conn, StoreError, Stores};
use crate::versioning::ObjectVersions;
use crate::versioning::content::Content;

use super::report::{Conflict, kind_name, owner_label, owner_of};

pub(super) type Heads = BTreeMap<ObjectKind, BTreeMap<Slug, ObjectVersions>>;

/// What the plugin wants to hold.
pub(super) struct Wanted {
    pub objects: BTreeSet<(ObjectKind, Slug)>,
    /// api_call slug → its service.
    pub api_calls: BTreeMap<String, String>,
    pub hooks: BTreeSet<Slug>,
}

async fn personal<C: Conn>(
    tx: &Stores<C>,
    kind: ObjectKind,
    slug: &Slug,
) -> Result<bool, StoreError> {
    let scope = match kind {
        ObjectKind::Service => tx.service().scope_of(slug).await?,
        ObjectKind::ExternalApp => tx.external_app().scope_of(slug).await?,
        ObjectKind::Authorization => tx.authorization().scope_of(slug).await?,
        ObjectKind::Instance => tx.instance().scope_of(slug).await?,
        ObjectKind::Command => tx.command().scope_of(slug).await?,
        ObjectKind::Skill => tx.skill().scope_of(slug).await?,
        ObjectKind::Agent => tx.agent().scope_of(slug).await?,
        ObjectKind::Script => tx.script().scope_of(slug).await?,
        ObjectKind::Endpoint => tx.endpoint().scope_of(slug).await?,
    };
    Ok(matches!(scope, Some(Scope::User(_))))
}

pub(super) async fn find<C: Conn>(
    tx: &Stores<C>,
    heads: &Heads,
    ours: Option<Uuid>,
    names: &BTreeMap<Uuid, Slug>,
    wanted: &Wanted,
) -> Result<Vec<Conflict>, StoreError> {
    let mut out = Vec::new();
    let mut conflict = |kind: &'static str, slug: &str, owner: String| {
        out.push(Conflict {
            kind,
            slug: slug.to_owned(),
            owner,
        });
    };
    let foreign = |owner: Option<Uuid>| ours.is_none() || owner != ours;
    for (kind, slug) in &wanted.objects {
        let existing = heads.get(kind).and_then(|m| m.get(slug)).and_then(owner_of);
        if let Some(owner) = existing.filter(|o| foreign(*o)) {
            conflict(kind_name(*kind), slug.as_str(), owner_label(owner, names));
        }
        if personal(tx, *kind, slug).await? {
            conflict(kind_name(*kind), slug.as_str(), "personal".to_owned());
        }
    }
    // An api_call slug is global too: held by another space service (draft or approved) or a
    // personal one.
    let mut held: BTreeMap<String, (String, Option<Uuid>)> = BTreeMap::new();
    for (svc, o) in heads.get(&ObjectKind::Service).into_iter().flatten() {
        for v in [&o.approved, &o.pending].into_iter().flatten() {
            if let Ok(Content::Service(c)) = Content::parse(v.kind, &v.content) {
                for call in c.api_calls.keys() {
                    held.insert(call.clone(), (svc.as_str().to_owned(), v.plugin));
                }
            }
        }
    }
    for (call, service) in &wanted.api_calls {
        if let Some((holder, owner)) = held.get(call)
            && (holder != service || foreign(*owner))
        {
            conflict("api_call", call, owner_label(*owner, names));
        }
        if let Ok(slug) = call.parse::<Slug>()
            && matches!(tx.api_call().scope_of(&slug).await?, Some(Scope::User(_)))
        {
            conflict("api_call", call, "personal".to_owned());
        }
    }
    for hook in &wanted.hooks {
        let Some(owner) = tx.plugin().hook_owner(hook).await? else {
            continue;
        };
        if foreign(owner) {
            let label = match tx.hook().get(hook).await? {
                Some(h) if matches!(h.scope, Scope::User(_)) => "personal".to_owned(),
                _ => owner_label(owner, names),
            };
            conflict("hook", hook.as_str(), label);
        }
    }
    out.sort_by(|a, b| (a.kind, &a.slug).cmp(&(b.kind, &b.slug)));
    out.dedup();
    Ok(out)
}
