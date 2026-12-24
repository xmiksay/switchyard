//! `tags` façade — the label vocabulary of api_calls and scripts (labels only: an endpoint lists
//! its items explicitly), plus
//! the `api_call_tags`/`script_tags` membership joins. Membership-setting is
//! `pub(crate)`: it's an internal helper `store::api_call`/`store::script` use while
//! writing an aggregate, not something callers reach directly (a tag write always happens
//! as part of writing the api_call/script that carries it).

use std::collections::BTreeSet;

use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, DatabaseConnection, EntityTrait,
    QueryFilter, QuerySelect, QueryTrait, Set,
};
use uuid::Uuid;

use crate::entity::{api_call_tags, api_calls, script_tags, scripts, tags};
use crate::model::{Scope, Tag};

use super::conn::Conn;
use super::{StoreError, db_err, in_scope, parse_slug};

#[derive(Clone)]
pub struct TagStore<C = DatabaseConnection> {
    db: C,
}

impl<C: Conn> TagStore<C> {
    pub fn new(db: C) -> Self {
        Self { db }
    }

    /// The tags attached to at least one api_call or script in `scopes`. The vocabulary is a
    /// global table, but a tag used only by another user's personal objects is metadata about
    /// them, so it is listed only to a caller who can see one of those objects.
    pub async fn list_in(&self, scopes: &[Scope]) -> Result<BTreeSet<Tag>, StoreError> {
        if scopes.is_empty() {
            return Ok(BTreeSet::new());
        }
        let call_ids = api_calls::Entity::find()
            .select_only()
            .column(api_calls::Column::Id)
            .filter(in_any_scope(api_calls::Column::OwnerId, scopes))
            .into_query();
        let script_ids = scripts::Entity::find()
            .select_only()
            .column(scripts::Column::Id)
            .filter(in_any_scope(scripts::Column::OwnerId, scopes))
            .into_query();
        let call_tag_ids = api_call_tags::Entity::find()
            .select_only()
            .column(api_call_tags::Column::TagId)
            .filter(api_call_tags::Column::ApiCallId.in_subquery(call_ids))
            .into_query();
        let script_tag_ids = script_tags::Entity::find()
            .select_only()
            .column(script_tags::Column::TagId)
            .filter(script_tags::Column::ScriptId.in_subquery(script_ids))
            .into_query();
        let rows = tags::Entity::find()
            .filter(
                Condition::any()
                    .add(tags::Column::Id.in_subquery(call_tag_ids))
                    .add(tags::Column::Id.in_subquery(script_tag_ids)),
            )
            .all(&self.db)
            .await
            .map_err(db_err("tag::list_in"))?;
        rows.into_iter()
            .map(|r| parse_slug(&r.name).map(Tag))
            .collect()
    }

    pub(crate) async fn tags_for_api_call(
        &self,
        api_call_id: Uuid,
    ) -> Result<BTreeSet<Tag>, StoreError> {
        let ids: Vec<Uuid> = api_call_tags::Entity::find()
            .filter(api_call_tags::Column::ApiCallId.eq(api_call_id))
            .all(&self.db)
            .await
            .map_err(db_err("tag::tags_for_api_call"))?
            .into_iter()
            .map(|r| r.tag_id)
            .collect();
        self.tags_by_ids(&ids).await
    }

    pub(crate) async fn tags_for_script(
        &self,
        script_id: Uuid,
    ) -> Result<BTreeSet<Tag>, StoreError> {
        let ids: Vec<Uuid> = script_tags::Entity::find()
            .filter(script_tags::Column::ScriptId.eq(script_id))
            .all(&self.db)
            .await
            .map_err(db_err("tag::tags_for_script"))?
            .into_iter()
            .map(|r| r.tag_id)
            .collect();
        self.tags_by_ids(&ids).await
    }

    /// Replaces every tag membership row for `api_call_id` with `wanted`, creating any tag
    /// that doesn't exist yet. Takes the caller's connection (generic over
    /// [`ConnectionTrait`], matching `EndpointStore::replace_items`/`replace_aliases`
    /// and `ScriptStore::replace_instances`/`replace_params`) rather than opening its own
    /// transaction: `ApiCallStore::create`/`update` call this while their own row insert is
    /// still uncommitted on a separate transaction, so a second, independent transaction here
    /// couldn't see that row yet and every tag insert would trip the `api_call_tags` foreign
    /// key. Composing into the caller's transaction is what makes the api_call row and its
    /// tags commit — or fail — atomically, and is also what lets a reader never observe a
    /// half-updated tag set.
    pub(crate) async fn set_api_call_tags<K: ConnectionTrait>(
        &self,
        conn: &K,
        api_call_id: Uuid,
        wanted: &BTreeSet<Tag>,
    ) -> Result<(), StoreError> {
        api_call_tags::Entity::delete_many()
            .filter(api_call_tags::Column::ApiCallId.eq(api_call_id))
            .exec(conn)
            .await
            .map_err(db_err("tag::set_api_call_tags"))?;
        for tag in wanted {
            let tag_id = self.ensure(conn, tag).await?;
            api_call_tags::ActiveModel {
                api_call_id: Set(api_call_id),
                tag_id: Set(tag_id),
            }
            .insert(conn)
            .await
            .map_err(db_err("tag::set_api_call_tags"))?;
        }
        Ok(())
    }

    /// See [`Self::set_api_call_tags`] for why this takes the caller's connection instead of
    /// opening its own transaction.
    pub(crate) async fn set_script_tags<K: ConnectionTrait>(
        &self,
        conn: &K,
        script_id: Uuid,
        wanted: &BTreeSet<Tag>,
    ) -> Result<(), StoreError> {
        script_tags::Entity::delete_many()
            .filter(script_tags::Column::ScriptId.eq(script_id))
            .exec(conn)
            .await
            .map_err(db_err("tag::set_script_tags"))?;
        for tag in wanted {
            let tag_id = self.ensure(conn, tag).await?;
            script_tags::ActiveModel {
                script_id: Set(script_id),
                tag_id: Set(tag_id),
            }
            .insert(conn)
            .await
            .map_err(db_err("tag::set_script_tags"))?;
        }
        Ok(())
    }

    async fn tags_by_ids(&self, ids: &[Uuid]) -> Result<BTreeSet<Tag>, StoreError> {
        if ids.is_empty() {
            return Ok(BTreeSet::new());
        }
        let rows = tags::Entity::find()
            .filter(tags::Column::Id.is_in(ids.to_vec()))
            .all(&self.db)
            .await
            .map_err(db_err("tag::tags_by_ids"))?;
        rows.into_iter()
            .map(|r| parse_slug(&r.name).map(Tag))
            .collect()
    }

    /// Gets-or-creates a tag row for `tag.0`'s name, returning its primary key. Takes a
    /// generic connection so it can run inside the caller's transaction.
    async fn ensure<K: ConnectionTrait>(&self, conn: &K, tag: &Tag) -> Result<Uuid, StoreError> {
        if let Some(row) = tags::Entity::find()
            .filter(tags::Column::Name.eq(tag.0.as_str()))
            .one(conn)
            .await
            .map_err(db_err("tag::ensure"))?
        {
            return Ok(row.id);
        }
        let id = Uuid::new_v4();
        let active = tags::ActiveModel {
            id: Set(id),
            name: Set(tag.0.as_str().to_owned()),
            ..Default::default()
        };
        // A concurrent insert of the same name would trip the unique index; treat that race
        // as "someone else just created it" and look the row up again rather than surface a
        // raw constraint violation.
        if active.insert(conn).await.is_ok() {
            return Ok(id);
        }
        tags::Entity::find()
            .filter(tags::Column::Name.eq(tag.0.as_str()))
            .one(conn)
            .await
            .map_err(db_err("tag::ensure"))?
            .map(|r| r.id)
            .ok_or(StoreError::Db)
    }
}

fn in_any_scope<C: ColumnTrait>(owner_col: C, scopes: &[Scope]) -> Condition {
    scopes
        .iter()
        .fold(Condition::any(), |c, s| c.add(in_scope(owner_col, *s)))
}
