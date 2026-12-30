//! `GET /api/state/partitions` (issue #81): the state partitions a caller may pick — the space,
//! its own personal one, and every draft layer that holds state or may (a pending script or
//! command, what a draft run writes from) — each with its own key count and whether the caller
//! may change it.

use crate::authz;
use crate::model::{ObjectKind, Scope, VersionStatus};
use crate::server::state::AppState;

use super::script_state_views::{PartitionRef, PartitionView, PartitionsView};
use super::{ApiError, Caller};

/// The partitions the caller may read.
pub(crate) async fn partitions_as(
    state: &AppState,
    caller: &Caller,
) -> Result<PartitionsView, ApiError> {
    let store = state.stores().state();
    let p = &caller.principal;
    let mut out = Vec::new();
    let mut named = vec![(PartitionRef::Space, Scope::Space)];
    if let Some(mine) = p.personal_scope() {
        named.push((PartitionRef::Personal, mine));
    }
    for (name, scope) in named {
        let realm = match scope {
            Scope::Space => authz::StateRealm::Space,
            Scope::User(o) => authz::StateRealm::Personal(o),
        };
        if authz::can_read_state(p, realm).is_err() {
            continue;
        }
        out.push(PartitionView {
            partition: name.label(),
            kind: if name == PartitionRef::Space {
                "space"
            } else {
                "personal"
            },
            keys: store
                .own_keys(scope.into())
                .await
                .map_err(ApiError::from_store)?,
            writable: authz::can_write_state(p, realm).is_ok(),
            version_id: None,
            object_kind: None,
            slug: None,
            author: None,
        });
    }
    let layers = store.layers().await.map_err(ApiError::from_store)?;
    let pending = state
        .stores()
        .version()
        .current()
        .await
        .map_err(ApiError::from_store)?
        .into_iter()
        .filter(|v| v.status == VersionStatus::Pending)
        .filter(|v| {
            layers.contains_key(&v.id) || matches!(v.kind, ObjectKind::Script | ObjectKind::Command)
        });
    for v in pending {
        let realm = authz::StateRealm::Draft { author: v.author };
        if authz::can_read_state(p, realm).is_err() {
            continue;
        }
        let name = PartitionRef::Draft(v.id);
        out.push(PartitionView {
            partition: name.label(),
            kind: "draft",
            keys: layers.get(&v.id).copied().unwrap_or(0),
            writable: authz::can_write_state(p, realm).is_ok(),
            version_id: Some(v.id),
            object_kind: Some(v.kind),
            slug: Some(v.slug.as_str().to_owned()),
            author: v.author,
        });
    }
    Ok(PartitionsView {
        max_keys: state.cfg.state.max_keys,
        partitions: out,
    })
}
