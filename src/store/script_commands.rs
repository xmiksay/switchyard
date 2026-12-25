//! A script's `command()` manifest (`script_commands`, Fáze 4) — split from `script.rs` to keep
//! it under the line cap. Commands are space objects, so only a space script names any.

use std::collections::BTreeSet;

use sea_orm::{ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, Set};
use uuid::Uuid;

use crate::authz::scope_rules::Reference;
use crate::entity::script_commands;
use crate::model::{Scope, Slug};

use super::conn::Conn;
use super::{CommandStore, ScriptStore, StoreError, check_reference, db_err};

impl<C: Conn> ScriptStore<C> {
    fn commands(&self) -> CommandStore<C> {
        CommandStore::new(self.conn().clone(), self.instances().clone())
    }

    pub(super) async fn load_commands(
        &self,
        script_id: Uuid,
    ) -> Result<BTreeSet<Slug>, StoreError> {
        let rows = script_commands::Entity::find()
            .filter(script_commands::Column::ScriptId.eq(script_id))
            .all(self.conn())
            .await
            .map_err(db_err("script::load_commands"))?;
        let commands = self.commands();
        let mut out = BTreeSet::new();
        for row in rows {
            out.insert(commands.slug_by_id(row.command_id).await?);
        }
        Ok(out)
    }

    pub(super) async fn replace_commands<K: ConnectionTrait>(
        &self,
        conn: &K,
        scope: Scope,
        script_id: Uuid,
        manifest: &BTreeSet<Slug>,
    ) -> Result<(), StoreError> {
        script_commands::Entity::delete_many()
            .filter(script_commands::Column::ScriptId.eq(script_id))
            .exec(conn)
            .await
            .map_err(db_err("script::replace_commands"))?;
        let commands = self.commands();
        for slug in manifest {
            let target = check_reference(
                Reference::SameScope("script", "command"),
                scope,
                commands.scope_of(slug).await?,
            )?;
            script_commands::ActiveModel {
                script_id: Set(script_id),
                command_id: Set(commands.id_by_slug(target, slug).await?),
            }
            .insert(conn)
            .await
            .map_err(db_err("script::replace_commands"))?;
        }
        Ok(())
    }
}
