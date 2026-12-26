//! Closing a change set and reading its audit row (`change_sets`): split from `version.rs`.

use std::collections::BTreeSet;

use chrono::Utc;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set, Statement};
use uuid::Uuid;

use crate::entity::{change_sets, versions};
use crate::model::Decision;

use super::conn::Conn;
use super::{StoreError, VersionStore, db_err};

/// How a decision was made, for its `change_sets` row.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Audit {
    /// Four eyes were enforced (no author approved).
    pub four_eyes: bool,
    /// Its author proposed and approved it in one step ("save and approve", Fáze H).
    pub applied_directly: bool,
}

impl<C: Conn> VersionStore<C> {
    /// Closes `pending` with `decision` (`audit` goes into its `change_sets` row): writes the audit row and moves every version to the
    /// decision's status. An approval first supersedes `previous` (the objects' approved
    /// versions). Returns the change set id.
    pub(crate) async fn close(
        &self,
        pending: &[Uuid],
        previous: &[Uuid],
        decision: Decision,
        by: Option<Uuid>,
        set_hash: &str,
        audit: Audit,
    ) -> Result<Uuid, StoreError> {
        let id = Uuid::new_v4();
        change_sets::ActiveModel {
            id: Set(id),
            decision: Set(decision.as_str().to_owned()),
            set_hash: Set(set_hash.to_owned()),
            decided_by: Set(by),
            decided_at: Set(Utc::now().into()),
            four_eyes: Set(audit.four_eyes),
            applied_directly: Set(audit.applied_directly),
        }
        .insert(&self.db)
        .await
        .map_err(db_err("version::close"))?;
        if decision == Decision::Approved && !previous.is_empty() {
            versions::Entity::update_many()
                .col_expr(versions::Column::Status, "superseded".into())
                .filter(versions::Column::Id.is_in(previous.iter().copied()))
                .exec(&self.db)
                .await
                .map_err(db_err("version::close"))?;
        }
        versions::Entity::update_many()
            .col_expr(versions::Column::Status, decision.status().as_str().into())
            .col_expr(versions::Column::ChangeSetId, Some(id).into())
            .col_expr(
                versions::Column::Sealed,
                Option::<serde_json::Value>::None.into(),
            )
            .filter(versions::Column::Id.is_in(pending.iter().copied()))
            .exec(&self.db)
            .await
            .map_err(db_err("version::close"))?;
        // A draft's state layer dies with its version's decision (design §5).
        for layer in pending {
            self.db
                .execute(Statement::from_sql_and_values(
                    self.db.get_database_backend(),
                    "DELETE FROM state_entries WHERE layer = $1",
                    [(*layer).into()],
                ))
                .await
                .map_err(db_err("version::close"))?;
        }
        Ok(id)
    }

    /// Which of the change sets `ids` their author applied directly ("save and approve").
    pub async fn applied_directly(&self, ids: &[Uuid]) -> Result<BTreeSet<Uuid>, StoreError> {
        if ids.is_empty() {
            return Ok(BTreeSet::new());
        }
        Ok(change_sets::Entity::find()
            .filter(change_sets::Column::Id.is_in(ids.iter().copied()))
            .filter(change_sets::Column::AppliedDirectly.eq(true))
            .all(&self.db)
            .await
            .map_err(db_err("change_set::applied_directly"))?
            .into_iter()
            .map(|r| r.id)
            .collect())
    }
}
