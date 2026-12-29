//! The drafts one [`super::apply`] makes: each object of the manifest classified against its
//! head (created / updated / unchanged), `token` configs turned into authorizations, instances
//! keeping their human binding (I5), and tombstones for what the manifest no longer has.

use std::collections::{BTreeMap, BTreeSet};

use uuid::Uuid;

use crate::model::{ObjectKind, Scope, Slug};
use crate::pack::{Pack, convert};
use crate::store::{Stores, TxConn};
use crate::versioning::content::{
    AuthorizationContent, Content, InstanceContent, ServiceContent, same_content,
};
use crate::versioning::{DraftChange, ObjectVersions};

use super::apply::{head, origin_of, slug, token_key_of};
use super::conflicts::Heads;
use super::manifest::{ConfigItem, Manifest};
use super::report::{
    ApplyInput, ApplyReport, Change, PluginError, SecretInput, kind_name, owner_of,
};

/// What the `token` configs need beside the drafts.
#[derive(Default)]
pub(super) struct Credentials {
    /// Authorization slugs that exist (or are drafted now): their instances get them.
    pub available: BTreeSet<String>,
    /// Approved authorizations whose credential changes at once.
    pub now: Vec<(Slug, SecretInput)>,
    pub missing: BTreeSet<String>,
}

/// The object's head, or its approved version while an uninstall's tombstone is pending: what a
/// new apply brings back, binding (I5) included.
fn current_content(
    heads: &Heads,
    kind: ObjectKind,
    slug: &Slug,
) -> Result<Option<Content>, PluginError> {
    head(heads, kind, slug)
        .and_then(|o| o.head().or(o.approved.as_ref()))
        .map(|v| Content::parse(v.kind, &v.content))
        .transpose()
        .map_err(Into::into)
}

pub(super) struct Plan<'a> {
    pub heads: &'a Heads,
    pub id: Uuid,
    pub changes: Vec<DraftChange>,
    pub report: &'a mut ApplyReport,
}

impl Plan<'_> {
    /// Classifies `content` against the object's head and drafts it unless unchanged.
    pub(super) fn push(&mut self, slug: Slug, content: Content) -> Result<Change, PluginError> {
        let kind = content.kind();
        let value = content.to_value()?;
        let change = match head(self.heads, kind, &slug).and_then(ObjectVersions::head) {
            None => Change::Created,
            Some(h) if same_content(kind, &h.content, &value) && h.plugin == Some(self.id) => {
                Change::Unchanged
            }
            Some(_) => Change::Updated,
        };
        self.report.object(kind_name(kind), slug.as_str(), change);
        if change != Change::Unchanged {
            self.changes.push(DraftChange::Upsert {
                slug,
                content: Box::new(content),
                secret: None,
                expires_at: None,
                plugin: Some(self.id),
            });
        }
        Ok(change)
    }

    pub(super) async fn authorizations(
        &mut self,
        tx: &Stores<TxConn<'_>>,
        manifest: &Manifest,
        input: &ApplyInput,
    ) -> Result<Credentials, PluginError> {
        let mut out = Credentials::default();
        for (key, item) in &manifest.config {
            let ConfigItem::Token(t) = item else {
                continue;
            };
            let auth = slug(&manifest.authorization_slug(key))?;
            let content = Content::Authorization(AuthorizationContent {
                kind: "token".to_owned(),
                flow: None,
                app: None,
                header_name: t.header_name.clone(),
                value_template: t.value_template.clone(),
                placement: t.placement.clone().filter(|p| p != "header"),
            });
            let o = head(self.heads, ObjectKind::Authorization, &auth);
            // A pending uninstall's tombstone does not end it: re-drafting brings it back.
            let alive = o.is_some_and(|o| o.head().is_some() || o.approved.is_some());
            let live = o.is_some_and(|o| o.approved.is_some());
            match input.secrets.get(key) {
                Some(secret) if live => {
                    self.push(auth.clone(), content)?;
                    out.now.push((auth.clone(), secret.clone()));
                }
                Some(secret) => {
                    let change = if alive {
                        Change::Updated
                    } else {
                        Change::Created
                    };
                    self.report
                        .object(kind_name(ObjectKind::Authorization), auth.as_str(), change);
                    self.changes.push(DraftChange::Upsert {
                        slug: auth.clone(),
                        content: Box::new(content),
                        secret: Some(secret.value.clone()),
                        expires_at: secret.expires_at,
                        plugin: Some(self.id),
                    });
                }
                None if alive => {
                    self.push(auth.clone(), content)?;
                    let has_value = match tx.authorization().get(Scope::Space, &auth).await? {
                        Some(a) => a.credential.is_some(),
                        None => o
                            .and_then(|o| o.pending.as_ref())
                            .is_some_and(|p| p.has_sealed),
                    };
                    if !has_value {
                        out.missing.insert(key.clone());
                    }
                }
                None => {
                    out.missing.insert(key.clone());
                    continue;
                }
            }
            out.available.insert(auth.as_str().to_owned());
        }
        Ok(out)
    }

    pub(super) async fn services(
        &mut self,
        tx: &Stores<TxConn<'_>>,
        pack: &Pack,
    ) -> Result<(), PluginError> {
        for (s, svc) in &pack.services {
            let sslug = slug(s)?;
            let calls: BTreeMap<_, _> = pack
                .api_calls
                .iter()
                .filter(|(_, c)| &c.service == s)
                .map(|(k, c)| (k.clone(), c.clone()))
                .collect();
            let old = match current_content(self.heads, ObjectKind::Service, &sslug)? {
                Some(Content::Service(c)) => Some(c),
                _ => None,
            };
            let old_calls = old
                .as_ref()
                .map(|c| c.api_calls.clone())
                .unwrap_or_default();
            for (k, c) in &calls {
                let change = match old_calls.get(k) {
                    None => Change::Created,
                    Some(p) if p == c => Change::Unchanged,
                    Some(_) => Change::Updated,
                };
                self.report.object("api_call", k.clone(), change);
            }
            for k in old_calls.keys().filter(|k| !calls.contains_key(*k)) {
                self.report.object("api_call", k.clone(), Change::Deleted);
            }
            if let Some(old) = &old
                && origin_of(&old.service) != origin_of(svc)
            {
                self.ensure_unbound(tx, &sslug).await?;
            }
            self.push(
                sslug,
                Content::Service(ServiceContent {
                    service: svc.clone(),
                    api_calls: calls,
                }),
            )?;
        }
        Ok(())
    }

    /// I5: a service whose origin an authorized instance is bound to keeps that origin.
    async fn ensure_unbound(
        &self,
        tx: &Stores<TxConn<'_>>,
        service: &Slug,
    ) -> Result<(), PluginError> {
        let drafted = self
            .heads
            .get(&ObjectKind::Instance)
            .into_iter()
            .flatten()
            .any(|(_, o)| {
                matches!(o.head_content(), Ok(Some(Content::Instance(i)))
                    if i.service == service.as_str() && i.authorization.is_some())
            });
        if drafted || tx.instance().authorized_over_service(service).await? > 0 {
            return Err(PluginError::Invalid(vec![format!(
                "service {:?}: an instance with an authorization is bound to its origin; \
                 unbind it before changing the origin",
                service.as_str()
            )]));
        }
        Ok(())
    }

    pub(super) fn instances(
        &mut self,
        manifest: &Manifest,
        pack: &Pack,
        credentials: &Credentials,
    ) -> Result<(), PluginError> {
        for (s, inst) in &pack.instances {
            let islug = slug(s)?;
            let origin = pack
                .services
                .get(&inst.service)
                .and_then(origin_of)
                .ok_or_else(|| {
                    PluginError::Invalid(vec![format!("instance {s:?}: no service origin")])
                })?;
            let model = convert::instance_from_pack(Scope::Space, islug.clone(), inst, &origin)
                .map_err(|e| PluginError::Invalid(vec![e.to_string()]))?;
            let mut content = InstanceContent::from_model(&model).ok_or_else(|| {
                PluginError::Invalid(vec![format!("instance {s:?} needs a service")])
            })?;
            if let Some(Content::Instance(old)) =
                current_content(self.heads, ObjectKind::Instance, &islug)?
            {
                if old.authorization.is_some()
                    && (old.service != content.service || old.bound_origin != content.bound_origin)
                {
                    return Err(PluginError::Invalid(vec![format!(
                        "instance {s:?} has an authorization bound to {}; unbind it before \
                         changing its service or origin",
                        old.bound_origin
                    )]));
                }
                content.authorization = old.authorization;
                content.scopes = old.scopes;
                content.audience = old.audience;
            }
            if content.authorization.is_none()
                && let Some(key) = token_key_of(manifest, s)
            {
                let auth = manifest.authorization_slug(key);
                if credentials.available.contains(&auth) {
                    content.authorization = Some(auth);
                }
            }
            self.push(islug, Content::Instance(content))?;
        }
        Ok(())
    }

    /// The plugin's objects the manifest no longer has: tombstones (instances before services).
    pub(super) fn tombstones(&mut self, keep: &BTreeSet<(ObjectKind, Slug)>) {
        let mut gone: Vec<(ObjectKind, Slug)> = Vec::new();
        for (kind, objects) in self.heads {
            for (slug, o) in objects {
                let ours = owner_of(o) == Some(Some(self.id));
                if ours && o.head().is_some() && !keep.contains(&(*kind, slug.clone())) {
                    gone.push((*kind, slug.clone()));
                }
            }
        }
        gone.sort_by(|a, b| b.cmp(a));
        for (kind, slug) in gone {
            self.report
                .object(kind_name(kind), slug.as_str(), Change::Deleted);
            self.changes.push(DraftChange::Delete { kind, slug });
        }
    }
}
