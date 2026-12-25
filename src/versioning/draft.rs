//! Proposing changes to space objects: every surface that changes the space (admin API, MCP
//! control plane, pack import, `make seed`) ends here and produces only pending versions
//! (design §2). One transaction under the drafts lock: apply the changes, cascade
//! ([`Heads::recompute`]), persist, then validate the affected change sets by materializing them
//! into a savepoint that is rolled back ([`super::check`]).

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use sea_orm::{DatabaseTransaction, TransactionTrait};
use uuid::Uuid;

use crate::model::{ObjectKey, ObjectKind, Slug, VersionRecord};
use crate::secret::Secret;
use crate::store::{Conn, StoreError, Stores};

use super::content::{Content, ContentError, InstanceContent};
use super::heads::{Head, Heads, Op, new_pending};

/// One change to the space.
pub enum DraftChange {
    Upsert {
        slug: Slug,
        content: Box<Content>,
        /// A credential / client secret for an object with no approved version yet (T7).
        secret: Option<Secret>,
        /// A new token authorization's expiry.
        expires_at: Option<DateTime<Utc>>,
        /// The plugin proposing it (Fáze 5); `None` keeps the object's provenance.
        plugin: Option<Uuid>,
    },
    Delete {
        kind: ObjectKind,
        slug: Slug,
    },
}

impl DraftChange {
    pub fn upsert(slug: Slug, content: Content) -> Self {
        DraftChange::Upsert {
            slug,
            content: Box::new(content),
            secret: None,
            expires_at: None,
            plugin: None,
        }
    }

    fn key(&self) -> ObjectKey {
        match self {
            DraftChange::Upsert { slug, content, .. } => (content.kind(), slug.clone()),
            DraftChange::Delete { kind, slug } => (*kind, slug.clone()),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DraftError {
    #[error("{0} {1:?} not found")]
    NotFound(ObjectKind, String),
    #[error("{0}")]
    Conflict(String),
    /// The space after the change would not validate; every problem found.
    #[error("invalid: {}", .0.join("; "))]
    Invalid(Vec<String>),
    #[error(transparent)]
    Content(#[from] ContentError),
    #[error(transparent)]
    Store(StoreError),
}

impl From<StoreError> for DraftError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::Conflict(m) => DraftError::Conflict(m),
            other => DraftError::Store(other),
        }
    }
}

/// Applies `changes` as pending versions authored by `author` (`None`: the CLI). Returns the
/// pending version of every changed object that still has one (a withdrawn draft has none).
pub async fn propose(
    stores: &Stores,
    author: Option<Uuid>,
    changes: Vec<DraftChange>,
) -> Result<Vec<VersionRecord>, DraftError> {
    let txn = stores.db().begin().await.map_err(db)?;
    let out = propose_in(stores, &txn, author, changes).await?;
    txn.commit().await.map_err(db)?;
    Ok(out)
}

/// [`propose`] inside the caller's transaction (T1 of Fáze 5: a plugin's row, drafts and hooks
/// commit together); the caller commits.
pub async fn propose_in(
    stores: &Stores,
    txn: &DatabaseTransaction,
    author: Option<Uuid>,
    changes: Vec<DraftChange>,
) -> Result<Vec<VersionRecord>, DraftError> {
    let tx = stores.in_txn(txn);
    tx.version().lock().await?;
    let mut heads = Heads::from_versions(tx.version().current().await?);

    let mut touched: BTreeSet<ObjectKey> = BTreeSet::new();
    let mut sidecars = Vec::new();
    for change in changes {
        let key = change.key();
        touched.insert(key.clone());
        match change {
            DraftChange::Upsert {
                slug,
                content,
                secret,
                expires_at,
                plugin,
            } => {
                upsert(&tx, &mut heads, author, slug.clone(), *content, plugin).await?;
                // An authorization's expiry is always the body's (so a draft's can be cleared);
                // a secret only ever replaces the stored one.
                if secret.is_some() || key.0 == ObjectKind::Authorization {
                    sidecars.push((key, secret, expires_at));
                }
            }
            DraftChange::Delete { kind, slug } => {
                for key in delete(&mut heads, author, kind, slug)? {
                    touched.insert(key);
                }
            }
        }
    }
    heads
        .recompute(author)
        .map_err(|cycle| DraftError::Invalid(vec![cycle_message(&cycle)]))?;
    persist(&tx, &heads).await?;
    for (key, secret, expires_at) in sidecars {
        let Some(pending) = heads
            .0
            .get(&key)
            .filter(|h| h.live().is_none())
            .and_then(|h| h.pending.as_ref())
        else {
            continue;
        };
        // `None` keeps the stored secret, as `AuthorizationStore::set_credential` does.
        if let Some(secret) = &secret {
            tx.version().set_sealed(pending.id, Some(secret)).await?;
        }
        if key.0 == ObjectKind::Authorization {
            tx.version().set_expires_at(pending.id, expires_at).await?;
        }
    }

    let affected = affected_versions(&heads, &touched);
    let check = {
        let sp = txn.begin().await.map_err(db)?;
        let result = super::check(&stores.in_txn(&sp), &affected).await;
        drop(sp);
        result
    };
    check.map_err(DraftError::Invalid)?;

    Ok(touched
        .iter()
        .filter_map(|k| heads.0.get(k).and_then(|h| h.pending.clone()))
        .collect())
}

fn db(e: sea_orm::DbErr) -> DraftError {
    DraftError::Store(crate::store::db_err("versioning::propose")(e))
}

async fn upsert<C: Conn>(
    tx: &Stores<C>,
    heads: &mut Heads,
    author: Option<Uuid>,
    slug: Slug,
    content: Content,
    plugin: Option<Uuid>,
) -> Result<(), DraftError> {
    let kind = content.kind();
    let value = content.to_value()?;
    let key = (kind, slug.clone());
    let head = heads.0.entry(key).or_insert(Head {
        approved: None,
        pending: None,
        op: Op::Keep,
        withdrawn: None,
    });
    if let Some(p) = head.pending.as_mut() {
        // A version records only its last editor, and four-eyes bars exactly that author: an
        // unchanged re-save must not take authorship, or it would let the real author approve.
        let provenance = plugin.is_none_or(|id| p.plugin == Some(id));
        if !p.deleted && p.content == value && provenance {
            return Ok(());
        }
        p.content = value;
        p.deleted = false;
        p.author = author;
        p.plugin = plugin.or(p.plugin);
        if head.op == Op::Keep {
            head.op = Op::Update;
        }
        return Ok(());
    }
    if let Some(live) = head.live()
        && live.content == value
    {
        return Ok(()); // nothing to change
    }
    // An approved tombstone holds no live row: a personal object may have taken the slug since.
    if head.live().is_none() {
        taken_by_personal(tx, kind, &slug).await?;
    }
    // Provenance follows the living object only: a tombstone's plugin does not reach a newcomer.
    let inherited = head.live().and_then(|l| l.plugin);
    let base = head.approved.clone().unwrap_or_else(|| VersionRecord {
        object_id: Uuid::new_v4(),
        ..new_pending_seed(kind, slug)
    });
    let mut pending = new_pending(
        &base,
        value,
        false,
        author,
        String::new(),
        Default::default(),
    );
    pending.plugin = plugin.or(inherited);
    head.pending = Some(pending);
    head.op = Op::Insert;
    Ok(())
}

/// A template record for a brand-new object (its ids are replaced by `new_pending`).
fn new_pending_seed(kind: ObjectKind, slug: Slug) -> VersionRecord {
    let now = Utc::now();
    VersionRecord {
        id: Uuid::nil(),
        object_id: Uuid::nil(),
        kind,
        slug,
        status: crate::model::VersionStatus::Pending,
        deleted: false,
        content: serde_json::Value::Null,
        hash: String::new(),
        author: None,
        change_set: None,
        pins: Default::default(),
        has_sealed: false,
        plugin: None,
        created_at: now,
        updated_at: now,
    }
}

/// Slugs are unique per kind across every scope (T8): a personal object already holding it wins.
async fn taken_by_personal<C: Conn>(
    tx: &Stores<C>,
    kind: ObjectKind,
    slug: &Slug,
) -> Result<(), DraftError> {
    let scope = match kind {
        ObjectKind::Service => tx.service().scope_of(slug).await?,
        ObjectKind::ExternalApp => tx.external_app().scope_of(slug).await?,
        ObjectKind::Authorization => tx.authorization().scope_of(slug).await?,
        ObjectKind::Instance => tx.instance().scope_of(slug).await?,
        ObjectKind::Command => tx.command().scope_of(slug).await?,
        ObjectKind::Script => tx.script().scope_of(slug).await?,
        ObjectKind::Endpoint => tx.endpoint().scope_of(slug).await?,
    };
    match scope {
        Some(_) => Err(DraftError::Conflict(format!(
            "{kind} slug {:?} is already taken (slugs are unique across the space and every \
             personal space)",
            slug.as_str()
        ))),
        None => Ok(()),
    }
}

/// A tombstone for an approved object, or the withdrawal of a never-approved draft. A service
/// that a space instance still uses is refused (roadmap 2b: space instances never detach; delete
/// them first). Returns every key it changed.
fn delete(
    heads: &mut Heads,
    author: Option<Uuid>,
    kind: ObjectKind,
    slug: Slug,
) -> Result<Vec<ObjectKey>, DraftError> {
    let changed = vec![(kind, slug.clone())];
    if kind == ObjectKind::Service {
        for (key, head) in &heads.0 {
            let over = head.current().is_some_and(|v| {
                !v.deleted
                    && serde_json::from_value::<InstanceContent>(v.content.clone())
                        .is_ok_and(|i| i.service == slug.as_str())
            });
            if key.0 == ObjectKind::Instance && over {
                return Err(DraftError::Conflict(format!(
                    "service {:?} is used by space instance {:?}; delete the instance first",
                    slug.as_str(),
                    key.1.as_str()
                )));
            }
        }
    }
    for key in &changed {
        let head = heads
            .0
            .get_mut(key)
            .filter(|h| h.current().is_some())
            .ok_or_else(|| DraftError::NotFound(key.0, key.1.as_str().to_owned()))?;
        match head.live().cloned() {
            Some(live) => match head.pending.as_mut() {
                Some(p) => {
                    p.content = live.content.clone();
                    p.deleted = true;
                    p.author = author;
                    if head.op == Op::Keep {
                        head.op = Op::Update;
                    }
                }
                None => {
                    head.pending = Some(new_pending(
                        &live,
                        live.content.clone(),
                        true,
                        author,
                        String::new(),
                        Default::default(),
                    ));
                    head.op = Op::Insert;
                }
            },
            None => {
                let pending = head.pending.take();
                if head.op != Op::Insert {
                    head.withdrawn = pending.map(|p| p.id);
                }
                head.op = Op::Keep;
            }
        }
    }
    Ok(changed)
}

/// "references form a cycle: endpoint:a → script:s → endpoint:a".
pub(crate) fn cycle_message(cycle: &[ObjectKey]) -> String {
    let path: Vec<String> = cycle
        .iter()
        .map(|(k, s)| format!("{k}:{}", s.as_str()))
        .collect();
    format!("references form a cycle: {}", path.join(" → "))
}

async fn persist<C: Conn>(tx: &Stores<C>, heads: &Heads) -> Result<(), DraftError> {
    let versions = tx.version();
    // Dependency order: a pin only ever names a version written before it.
    let order = heads
        .dependency_order()
        .map_err(|cycle| DraftError::Invalid(vec![cycle_message(&cycle)]))?;
    for head in order.iter().filter_map(|k| heads.0.get(k)) {
        match (&head.pending, head.op) {
            (Some(p), Op::Insert) => versions.insert(p).await?,
            (Some(p), Op::Update) => versions.update_pending(p).await?,
            _ => {}
        }
    }
    // Withdrawals last: the pins naming them were just recomputed away — except the pins of
    // other withdrawn drafts (a plugin's whole install withdrawn at once), so drop those first.
    let withdrawn: Vec<Uuid> = heads.0.values().filter_map(|h| h.withdrawn).collect();
    for id in &withdrawn {
        versions.clear_pins(*id).await?;
    }
    for id in withdrawn {
        versions.delete_pending(id).await?;
    }
    Ok(())
}

/// The pending versions of every change set that holds a touched object or an object referencing
/// one (a withdrawn draft leaves only its referrers to check).
fn affected_versions(heads: &Heads, touched: &BTreeSet<ObjectKey>) -> Vec<VersionRecord> {
    let seeds: BTreeSet<Uuid> = heads
        .pending()
        .filter(|v| touched.contains(&v.key()) || !heads.refs(&v.key()).is_disjoint(touched))
        .map(|v| v.id)
        .collect();
    let ids: BTreeSet<Uuid> = heads
        .change_sets()
        .into_iter()
        .filter(|s| !s.is_disjoint(&seeds))
        .flatten()
        .collect();
    heads
        .pending()
        .filter(|v| ids.contains(&v.id))
        .cloned()
        .collect()
}
