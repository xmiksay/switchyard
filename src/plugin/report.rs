//! What installing, updating or uninstalling a plugin did (or, in a dry run, would do), and why
//! it was refused.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::model::{ObjectKind, Slug};
use crate::secret::Secret;
use crate::store::StoreError;
use crate::versioning::ObjectVersions;
use crate::versioning::content::ContentError;

/// The installer's input: non-secret parameters and the secrets of `token` configs. Secrets come
/// only through a signed-in session (I4); the CLI passes none.
#[derive(Debug, Clone, Default)]
pub struct ApplyInput {
    pub params: BTreeMap<String, String>,
    pub secrets: BTreeMap<String, SecretInput>,
}

#[derive(Debug, Clone)]
pub struct SecretInput {
    pub value: Secret,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Created,
    Updated,
    Unchanged,
    Deleted,
}

/// One object of the plugin: `kind` is a versioned kind, `api_call` or `hook`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ObjectChange {
    pub kind: &'static str,
    pub slug: String,
    pub change: Change,
}

/// A slug the plugin needs that something else holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Conflict {
    pub kind: &'static str,
    pub slug: String,
    /// `space`, `personal` or `plugin <slug>`.
    pub owner: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ApplyReport {
    pub plugin: String,
    pub version: String,
    pub dry_run: bool,
    /// Every object, in the order the drafts were made.
    pub objects: Vec<ObjectChange>,
    pub hooks: Vec<ObjectChange>,
    /// The `token` configs that hold no value yet.
    pub missing: BTreeSet<String>,
}

impl ApplyReport {
    pub(super) fn object(&mut self, kind: &'static str, slug: impl Into<String>, change: Change) {
        self.objects.push(ObjectChange {
            kind,
            slug: slug.into(),
            change,
        });
    }

    /// Whether anything at all changed (a re-apply of the same plugin is a no-op).
    pub fn is_no_op(&self) -> bool {
        self.objects
            .iter()
            .chain(&self.hooks)
            .all(|o| o.change == Change::Unchanged)
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct UninstallReport {
    pub plugin: String,
    pub objects: Vec<ObjectChange>,
    pub hooks: Vec<ObjectChange>,
    /// The plugin row is gone already (nothing of it was ever approved).
    pub removed: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    #[error("plugin {0:?} is not installed")]
    NotInstalled(String),
    /// `409 plugin_conflict`: nothing was written.
    #[error("the plugin's objects collide with existing ones")]
    Conflicts(Vec<Conflict>),
    /// `422`: the manifest, the input or the space after the change does not validate.
    #[error("invalid: {}", .0.join("; "))]
    Invalid(Vec<String>),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<ContentError> for PluginError {
    fn from(e: ContentError) -> Self {
        PluginError::Invalid(vec![e.to_string()])
    }
}

impl From<crate::versioning::DraftError> for PluginError {
    fn from(e: crate::versioning::DraftError) -> Self {
        use crate::versioning::DraftError as D;
        match e {
            D::Invalid(errors) => PluginError::Invalid(errors),
            D::Store(s) => PluginError::Store(s),
            other => PluginError::Invalid(vec![other.to_string()]),
        }
    }
}

pub(super) fn kind_name(kind: ObjectKind) -> &'static str {
    kind.as_str()
}

/// The plugin an existing object belongs to: `None` when there is no such object, `Some(None)`
/// when it belongs to no plugin.
pub(super) fn owner_of(o: &ObjectVersions) -> Option<Option<Uuid>> {
    o.pending.as_ref().or(o.approved.as_ref()).map(|v| v.plugin)
}

pub(super) fn owner_label(owner: Option<Uuid>, names: &BTreeMap<Uuid, Slug>) -> String {
    match owner {
        None => "space".to_owned(),
        Some(id) => match names.get(&id) {
            Some(slug) => format!("plugin {}", slug.as_str()),
            None => "another plugin".to_owned(),
        },
    }
}
