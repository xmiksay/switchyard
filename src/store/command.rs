//! `commands` façade (roadmap Fáze 4, Fáze 6): the row, its `command_params` and its
//! `command_env_from` (each instance in the command's own scope). A space command is versioned;
//! a personal one (Fáze 6) is its owner's, written at once, and runs only on their runners.

use std::collections::BTreeMap;
use std::time::Duration;

use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter,
    QueryOrder, Set,
};
use uuid::Uuid;

use crate::authz::scope_rules::Reference;
use crate::entity::{command_env_from, command_params, command_setup_instances, commands};
use crate::model::{CommandDef, CommandParam, Param, ParamLocation, RunnerSelector, Scope, Slug};

use super::InstanceStore;
use super::api_call_params::{data_type_to_str, str_to_data_type};
use super::conn::{Conn, Writes};
use super::{
    StoreError, check_reference, db_err, enum_values_to_json, in_scope, json_string_array,
    json_string_map, json_to_enum_values, parse_slug, slug_taken, string_map_to_json,
    strings_to_json,
};

#[derive(Clone)]
pub struct CommandStore<C = DatabaseConnection> {
    db: C,
    w: Writes,
    instances: InstanceStore<C>,
}

impl<C: Conn> CommandStore<C> {
    pub fn new(db: C, instances: InstanceStore<C>) -> Self {
        Self {
            db,
            instances,
            w: Writes::default(),
        }
    }

    pub(crate) fn with_writes(mut self, w: Writes) -> Self {
        self.w = w;
        self
    }

    pub async fn scope_of(&self, slug: &Slug) -> Result<Option<Scope>, StoreError> {
        Ok(commands::Entity::find()
            .filter(commands::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("commands::scope_of"))?
            .map(|row| Scope::from_owner(row.owner_id)))
    }

    pub async fn get(&self, scope: Scope, slug: &Slug) -> Result<Option<CommandDef>, StoreError> {
        let Some(row) = commands::Entity::find()
            .filter(in_scope(commands::Column::OwnerId, scope))
            .filter(commands::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("command::get"))?
        else {
            return Ok(None);
        };
        self.assemble(row).await.map(Some)
    }

    pub async fn list_all(&self, scope: Scope) -> Result<Vec<CommandDef>, StoreError> {
        let rows = commands::Entity::find()
            .filter(in_scope(commands::Column::OwnerId, scope))
            .order_by_asc(commands::Column::Slug)
            .all(&self.db)
            .await
            .map_err(db_err("command::list_all"))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(self.assemble(row).await?);
        }
        Ok(out)
    }

    pub async fn create(&self, command: &CommandDef) -> Result<(), StoreError> {
        if let Some(existing) = self.scope_of(&command.slug).await? {
            if existing != command.scope {
                return Err(slug_taken("command", &command.slug));
            }
            return Err(StoreError::Conflict(format!(
                "command {:?} already exists",
                command.slug.as_str()
            )));
        }
        super::pending_slug::ensure_not_pending(
            &self.db,
            command.scope,
            super::pending_slug::Held::Object("command"),
            "command",
            &command.slug,
        )
        .await?;
        let id = Uuid::new_v4();
        let txn = self.db.begin().await.map_err(db_err("command::create"))?;
        to_active_model(command, id, self.w.version_id(command.scope)?)
            .insert(&txn)
            .await
            .map_err(db_err("command::create"))?;
        self.replace_children(&txn, id, command).await?;
        self.w.bump(&txn).await?;
        txn.commit().await.map_err(db_err("command::create"))
    }

    pub async fn update(&self, command: &CommandDef) -> Result<(), StoreError> {
        let id = self.id_by_slug(command.scope, &command.slug).await?;
        let txn = self.db.begin().await.map_err(db_err("command::update"))?;
        to_active_model(command, id, self.w.version_id(command.scope)?)
            .update(&txn)
            .await
            .map_err(db_err("command::update"))?;
        self.replace_children(&txn, id, command).await?;
        self.w.bump(&txn).await?;
        txn.commit().await.map_err(db_err("command::update"))
    }

    pub async fn delete(&self, scope: Scope, slug: &Slug) -> Result<(), StoreError> {
        let id = self.id_by_slug(scope, slug).await?;
        let txn = self.db.begin().await.map_err(db_err("command::delete"))?;
        commands::Entity::delete_by_id(id)
            .exec(&txn)
            .await
            .map_err(super::in_use_err(
                "command::delete",
                format!("command {:?}", slug.as_str()),
            ))?;
        self.w.bump(&txn).await?;
        txn.commit().await.map_err(db_err("command::delete"))
    }

    pub(crate) async fn id_by_slug(&self, scope: Scope, slug: &Slug) -> Result<Uuid, StoreError> {
        commands::Entity::find()
            .filter(in_scope(commands::Column::OwnerId, scope))
            .filter(commands::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("command::id_by_slug"))?
            .map(|r| r.id)
            .ok_or(StoreError::NotFound)
    }

    pub(crate) async fn slug_by_id(&self, id: Uuid) -> Result<Slug, StoreError> {
        let row = commands::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(db_err("command::slug_by_id"))?
            .ok_or(StoreError::NotFound)?;
        parse_slug(&row.slug)
    }

    async fn assemble(&self, row: commands::Model) -> Result<CommandDef, StoreError> {
        let params = command_params::Entity::find()
            .filter(command_params::Column::CommandId.eq(row.id))
            .order_by_asc(command_params::Column::Position)
            .all(&self.db)
            .await
            .map_err(db_err("command::params"))?
            .into_iter()
            .map(param_from_row)
            .collect::<Result<Vec<_>, _>>()?;
        let mut env_from = BTreeMap::new();
        for r in command_env_from::Entity::find()
            .filter(command_env_from::Column::CommandId.eq(row.id))
            .all(&self.db)
            .await
            .map_err(db_err("command::env_from"))?
        {
            env_from.insert(r.var, self.instances.slug_by_id(r.instance_id).await?);
        }
        Ok(CommandDef {
            scope: Scope::from_owner(row.owner_id),
            slug: parse_slug(&row.slug)?,
            description: row.description,
            script: json_string_array(&row.script, "commands.script")?,
            params,
            env: json_string_map(&row.env, "commands.env")?,
            env_from,
            runner: RunnerSelector {
                labels: json_string_array(&row.runner_labels, "commands.runner_labels")?
                    .into_iter()
                    .collect(),
                image: row.runner_image,
            },
            max_duration: millis(row.max_duration_ms),
            queue_ttl: millis(row.queue_ttl_ms),
            max_output_bytes: row.max_output_bytes.max(0) as u32,
            setup: serde_json::from_value(row.setup)
                .map_err(|e| StoreError::Malformed(format!("commands.setup: {e}")))?,
            output_schema: row.output_schema,
            state: serde_json::from_value(row.state)
                .map_err(|e| StoreError::Malformed(format!("commands.state: {e}")))?,
        })
    }

    async fn replace_children<K: ConnectionTrait>(
        &self,
        conn: &K,
        id: Uuid,
        command: &CommandDef,
    ) -> Result<(), StoreError> {
        command_params::Entity::delete_many()
            .filter(command_params::Column::CommandId.eq(id))
            .exec(conn)
            .await
            .map_err(db_err("command::replace_params"))?;
        for (position, p) in command.params.iter().enumerate() {
            command_params::ActiveModel {
                id: Set(Uuid::new_v4()),
                command_id: Set(id),
                name: Set(p.param.name.clone()),
                data_type: Set(data_type_to_str(p.param.ty).to_owned()),
                required: Set(p.param.required),
                default_value: Set(p.param.default.clone()),
                enum_values: Set(enum_values_to_json(&p.param.enum_values)),
                position: Set(position as i32),
                description: Set(p.param.description.clone().unwrap_or_default()),
                pattern: Set(p.pattern.clone()),
            }
            .insert(conn)
            .await
            .map_err(db_err("command::replace_params"))?;
        }
        command_env_from::Entity::delete_many()
            .filter(command_env_from::Column::CommandId.eq(id))
            .exec(conn)
            .await
            .map_err(db_err("command::replace_env_from"))?;
        for (var, instance) in &command.env_from {
            let target = check_reference(
                Reference::SameScope("command", "instance"),
                command.scope,
                self.instances.scope_of(instance).await?,
            )?;
            command_env_from::ActiveModel {
                command_id: Set(id),
                var: Set(var.clone()),
                instance_id: Set(self.instances.id_by_slug(target, instance).await?),
            }
            .insert(conn)
            .await
            .map_err(db_err("command::replace_env_from"))?;
        }
        command_setup_instances::Entity::delete_many()
            .filter(command_setup_instances::Column::CommandId.eq(id))
            .exec(conn)
            .await
            .map_err(db_err("command::replace_setup"))?;
        for instance in crate::model::setup::setup_instances(&command.setup) {
            let instance = parse_slug(&instance)?;
            let target = check_reference(
                Reference::SameScope("command", "instance"),
                command.scope,
                self.instances.scope_of(&instance).await?,
            )?;
            command_setup_instances::ActiveModel {
                command_id: Set(id),
                instance_id: Set(self.instances.id_by_slug(target, &instance).await?),
            }
            .insert(conn)
            .await
            .map_err(db_err("command::replace_setup"))?;
        }
        Ok(())
    }
}

fn millis(ms: i32) -> Duration {
    Duration::from_millis(ms.max(0) as u64)
}

fn to_active_model(c: &CommandDef, id: Uuid, version_id: Option<Uuid>) -> commands::ActiveModel {
    let ms = |d: Duration| d.as_millis().min(i32::MAX as u128) as i32;
    commands::ActiveModel {
        id: Set(id),
        version_id: Set(version_id),
        scope_kind: Set(c.scope.kind().as_db().to_owned()),
        owner_id: Set(c.scope.owner_id()),
        slug: Set(c.slug.as_str().to_owned()),
        description: Set(c.description.clone()),
        script: Set(strings_to_json(&c.script)),
        env: Set(string_map_to_json(&c.env)),
        runner_labels: Set(serde_json::json!(c.runner.labels)),
        runner_image: Set(c.runner.image.clone()),
        max_duration_ms: Set(ms(c.max_duration)),
        queue_ttl_ms: Set(ms(c.queue_ttl)),
        max_output_bytes: Set(c.max_output_bytes.min(i32::MAX as u32) as i32),
        setup: Set(serde_json::to_value(&c.setup).unwrap_or_else(|_| serde_json::json!([]))),
        output_schema: Set(c.output_schema.clone()),
        state: Set(serde_json::to_value(&c.state).unwrap_or_else(|_| serde_json::json!({}))),
        ..Default::default()
    }
}

fn param_from_row(row: command_params::Model) -> Result<CommandParam, StoreError> {
    Ok(CommandParam {
        param: Param {
            name: row.name,
            location: ParamLocation::Local,
            ty: str_to_data_type(&row.data_type)?,
            required: row.required,
            default: row.default_value,
            fixed: None,
            enum_values: json_to_enum_values(row.enum_values, "command_params.enum_values")?,
            description: (!row.description.is_empty()).then_some(row.description),
            position: row.position,
        },
        pattern: row.pattern,
    })
}
