//! Reading space objects as versions: what the approved state is, and what is pending beside it.

use std::collections::BTreeMap;

use crate::model::{ObjectKind, Slug, VersionRecord};
use crate::store::{Conn, StoreError, Stores};

use super::content::{Content, ContentError};
use super::heads::Heads;

/// One space object's approved (alive) and pending versions.
#[derive(Debug, Clone, Default)]
pub struct ObjectVersions {
    pub approved: Option<VersionRecord>,
    pub pending: Option<VersionRecord>,
}

impl ObjectVersions {
    /// What the object is about to become (the pending version over the approved one); `None`
    /// when it does not exist or a tombstone is pending.
    pub fn head(&self) -> Option<&VersionRecord> {
        match &self.pending {
            Some(p) if p.deleted => None,
            Some(p) => Some(p),
            None => self.approved.as_ref(),
        }
    }

    pub fn head_content(&self) -> Result<Option<Content>, ContentError> {
        self.head()
            .map(|v| Content::parse(v.kind, &v.content))
            .transpose()
    }
}

fn split(heads: Heads) -> BTreeMap<Slug, ObjectVersions> {
    heads
        .0
        .into_iter()
        .map(|((_, slug), h)| {
            let approved = h.live().cloned();
            (
                slug,
                ObjectVersions {
                    approved,
                    pending: h.pending,
                },
            )
        })
        .filter(|(_, o)| o.approved.is_some() || o.pending.is_some())
        .collect()
}

/// The versions of space object `kind`/`slug`. Read without the drafts lock: what this returns
/// never feeds a proposal's persist (`Head::stored_author`).
pub async fn object<C: Conn>(
    stores: &Stores<C>,
    kind: ObjectKind,
    slug: &Slug,
) -> Result<ObjectVersions, StoreError> {
    let heads = Heads::from_versions(stores.version().current_of(kind, Some(slug)).await?);
    Ok(split(heads).remove(slug).unwrap_or_default())
}

/// Every space object of `kind`, by slug — including the ones that exist only as a draft.
/// Unlocked like [`object`].
pub async fn objects<C: Conn>(
    stores: &Stores<C>,
    kind: ObjectKind,
) -> Result<BTreeMap<Slug, ObjectVersions>, StoreError> {
    let heads = Heads::from_versions(stores.version().current_of(kind, None).await?);
    Ok(split(heads))
}
