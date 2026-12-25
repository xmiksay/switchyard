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
    fn agents(&self) -> super::AgentStore<C> {
        let skills = super::SkillStore::new(self.conn().clone());
        let endpoints = super::EndpointStore::new(self.conn().clone(), self.instances().clone());
        super::AgentStore::new(
            self.conn().clone(),
            skills,
            endpoints,
            self.instances().clone(),
        )
    }

    /// A script's `agent()` manifest (`script_agents`, Fáze 7): agents of its own scope.
    pub(super) async fn load_agents(&self, script_id: Uuid) -> Result<BTreeSet<Slug>, StoreError> {
        let rows = self
            .conn()
            .query_all(sea_orm::Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT agent_id FROM script_agents WHERE script_id = $1",
                [script_id.into()],
            ))
            .await
            .map_err(db_err("script::load_agents"))?;
        let agents = self.agents();
        let mut out = BTreeSet::new();
        for row in rows {
            let id: Uuid = row
                .try_get("", "agent_id")
                .map_err(db_err("script::load_agents"))?;
            out.insert(agents.slug_by_id(id).await?);
        }
        Ok(out)
    }

    pub(super) async fn replace_agents<K: ConnectionTrait>(
        &self,
        conn: &K,
        scope: Scope,
        script_id: Uuid,
        manifest: &BTreeSet<Slug>,
    ) -> Result<(), StoreError> {
        let stmt = |sql: &str, v: Vec<sea_orm::Value>| {
            sea_orm::Statement::from_sql_and_values(sea_orm::DatabaseBackend::Postgres, sql, v)
        };
        conn.execute(stmt(
            "DELETE FROM script_agents WHERE script_id = $1",
            vec![script_id.into()],
        ))
        .await
        .map_err(db_err("script::replace_agents"))?;
        let agents = self.agents();
        for slug in manifest {
            let target = check_reference(
                Reference::SameScope("script", "agent"),
                scope,
                agents.scope_of(slug).await?,
            )?;
            conn.execute(stmt(
                "INSERT INTO script_agents (script_id, agent_id) VALUES ($1, $2)",
                vec![
                    script_id.into(),
                    agents.id_by_slug(target, slug).await?.into(),
                ],
            ))
            .await
            .map_err(db_err("script::replace_agents"))?;
        }
        Ok(())
    }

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
