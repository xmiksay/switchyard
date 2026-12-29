//! `scripts` façade. [`ScriptStore::get`] mirrors `api_call.rs`'s composite read: the
//! script row, its `script_params`, its `script_instances` manifest (I1's *declarative* half —
//! the fixed, human-curated set of instances a script may name in `api()`, resolved here into
//! [`crate::model::ScriptDef::instances`], each in the script's own scope) and its tags.
//!
//! `scripts` stores its own [`crate::model::Budgets`] opinion (I6) as five nullable
//! columns, one per axis, rather than one JSONB blob — see the migration's module doc for
//! why every axis needs to be independently representable here.

use std::collections::BTreeSet;
use std::time::Duration;

use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter,
    QueryOrder, Set,
};
use uuid::Uuid;

use crate::authz::scope_rules::Reference;
use crate::entity::{script_instances, script_params, scripts};
use crate::model::{Param, ParamLocation, Scope, ScriptDef, Slug, Tag};

use super::InstanceStore;
use super::api_call_params::{data_type_to_str, str_to_data_type};
use super::conn::{Conn, Writes};
use super::{
    StoreError, TagStore, check_reference, db_err, enum_values_to_json, in_scope,
    json_to_enum_values, parse_slug, slug_taken,
};

/// A script plus the tags it carries — see [`super::api_call::TaggedApiCall`] for why this
/// pairing lives outside `model::ScriptDef` itself.
#[derive(Debug, Clone, PartialEq)]
pub struct TaggedScript {
    pub script: ScriptDef,
    pub tags: BTreeSet<Tag>,
}

#[derive(Clone)]
pub struct ScriptStore<C = DatabaseConnection> {
    db: C,
    w: Writes,
    instances: InstanceStore<C>,
}

impl<C: Conn> ScriptStore<C> {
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

    /// Which scope holds `slug`, if any — slugs are unique per kind across every scope, so this
    /// is the one lookup that needs no scope. Authorization starts here.
    pub async fn scope_of(&self, slug: &Slug) -> Result<Option<Scope>, StoreError> {
        Ok(scripts::Entity::find()
            .filter(scripts::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("scripts::scope_of"))?
            .map(|row| Scope::from_owner(row.owner_id)))
    }

    pub async fn get(&self, scope: Scope, slug: &Slug) -> Result<Option<TaggedScript>, StoreError> {
        let Some(row) = scripts::Entity::find()
            .filter(in_scope(scripts::Column::OwnerId, scope))
            .filter(scripts::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("script::get"))?
        else {
            return Ok(None);
        };
        self.assemble(row).await.map(Some)
    }

    pub async fn list_all(&self, scope: Scope) -> Result<Vec<TaggedScript>, StoreError> {
        let rows = scripts::Entity::find()
            .filter(in_scope(scripts::Column::OwnerId, scope))
            .order_by_asc(scripts::Column::Slug)
            .all(&self.db)
            .await
            .map_err(db_err("script::list_all"))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(self.assemble(row).await?);
        }
        Ok(out)
    }

    pub async fn create(&self, script: &ScriptDef, tags: &BTreeSet<Tag>) -> Result<(), StoreError> {
        if let Some(existing) = self.scope_of(&script.slug).await? {
            if existing != script.scope {
                return Err(slug_taken("script", &script.slug));
            }
            return Err(StoreError::Conflict(format!(
                "script {:?} already exists",
                script.slug.as_str()
            )));
        }
        super::pending_slug::ensure_not_pending(
            &self.db,
            script.scope,
            super::pending_slug::Held::Object("script"),
            "script",
            &script.slug,
        )
        .await?;
        let id = Uuid::new_v4();
        let txn = self.db.begin().await.map_err(db_err("script::create"))?;
        to_active_model(script, id, self.w.version_id(script.scope)?)
            .insert(&txn)
            .await
            .map_err(db_err("script::create"))?;
        replace_params(&txn, id, &script.params).await?;
        self.replace_instances(&txn, script.scope, id, &script.instances)
            .await?;
        self.replace_endpoints(&txn, script.scope, id, &script.endpoints)
            .await?;
        self.replace_agents(&txn, script.scope, id, &script.agents)
            .await?;
        self.replace_commands(&txn, script.scope, id, &script.commands)
            .await?;
        TagStore::new(self.db.clone())
            .set_script_tags(&txn, id, tags)
            .await?;
        self.w.bump(&txn).await?;
        txn.commit().await.map_err(db_err("script::create"))
    }

    pub async fn update(&self, script: &ScriptDef, tags: &BTreeSet<Tag>) -> Result<(), StoreError> {
        let id = self.id_by_slug(script.scope, &script.slug).await?;
        let txn = self.db.begin().await.map_err(db_err("script::update"))?;
        to_active_model(script, id, self.w.version_id(script.scope)?)
            .update(&txn)
            .await
            .map_err(db_err("script::update"))?;
        replace_params(&txn, id, &script.params).await?;
        self.replace_instances(&txn, script.scope, id, &script.instances)
            .await?;
        self.replace_endpoints(&txn, script.scope, id, &script.endpoints)
            .await?;
        self.replace_agents(&txn, script.scope, id, &script.agents)
            .await?;
        self.replace_commands(&txn, script.scope, id, &script.commands)
            .await?;
        TagStore::new(self.db.clone())
            .set_script_tags(&txn, id, tags)
            .await?;
        self.w.bump(&txn).await?;
        txn.commit().await.map_err(db_err("script::update"))
    }

    pub async fn delete(&self, scope: Scope, slug: &Slug) -> Result<(), StoreError> {
        let id = self.id_by_slug(scope, slug).await?;
        let txn = self.db.begin().await.map_err(db_err("script::delete"))?;
        scripts::Entity::delete_by_id(id)
            .exec(&txn)
            .await
            .map_err(super::in_use_err(
                "script::delete",
                format!("script {:?}", slug.as_str()),
            ))?;
        self.w.bump(&txn).await?;
        txn.commit().await.map_err(db_err("script::delete"))
    }

    pub(crate) async fn id_by_slug(&self, scope: Scope, slug: &Slug) -> Result<Uuid, StoreError> {
        scripts::Entity::find()
            .filter(in_scope(scripts::Column::OwnerId, scope))
            .filter(scripts::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("script::id_by_slug"))?
            .map(|r| r.id)
            .ok_or(StoreError::NotFound)
    }

    pub(crate) async fn slug_by_id(&self, id: Uuid) -> Result<Slug, StoreError> {
        let row = scripts::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(db_err("script::slug_by_id"))?
            .ok_or(StoreError::NotFound)?;
        parse_slug(&row.slug)
    }

    async fn assemble(&self, row: scripts::Model) -> Result<TaggedScript, StoreError> {
        let id = row.id;
        let params = load_script_params(&self.db, id).await?;
        let instances = self.load_instances(id).await?;
        let tags = TagStore::new(self.db.clone()).tags_for_script(id).await?;
        let mut script = to_model(row, params, instances)?;
        script.endpoints = self.load_endpoints(id).await?;
        script.commands = self.load_commands(id).await?;
        script.agents = self.load_agents(id).await?;
        Ok(TaggedScript { script, tags })
    }

    async fn load_instances(&self, script_id: Uuid) -> Result<BTreeSet<Slug>, StoreError> {
        let rows = script_instances::Entity::find()
            .filter(script_instances::Column::ScriptId.eq(script_id))
            .all(&self.db)
            .await
            .map_err(db_err("script::load_instances"))?;
        let mut out = BTreeSet::new();
        for row in rows {
            out.insert(self.instances.slug_by_id(row.instance_id).await?);
        }
        Ok(out)
    }

    pub(super) fn conn(&self) -> &C {
        &self.db
    }

    pub(super) fn instances(&self) -> &InstanceStore<C> {
        &self.instances
    }

    async fn replace_instances<K: ConnectionTrait>(
        &self,
        conn: &K,
        scope: Scope,
        script_id: Uuid,
        manifest: &BTreeSet<Slug>,
    ) -> Result<(), StoreError> {
        script_instances::Entity::delete_many()
            .filter(script_instances::Column::ScriptId.eq(script_id))
            .exec(conn)
            .await
            .map_err(db_err("script::replace_instances"))?;
        for slug in manifest {
            // I1 + "space never calls personal": the manifest stays in the script's own scope.
            let target = check_reference(
                Reference::SameScope("script", "instance"),
                scope,
                self.instances.scope_of(slug).await?,
            )?;
            let instance_id = self.instances.id_by_slug(target, slug).await?;
            script_instances::ActiveModel {
                script_id: Set(script_id),
                instance_id: Set(instance_id),
            }
            .insert(conn)
            .await
            .map_err(db_err("script::replace_instances"))?;
        }
        Ok(())
    }
}

fn to_active_model(script: &ScriptDef, id: Uuid, version_id: Option<Uuid>) -> scripts::ActiveModel {
    let b = &script.budgets;
    scripts::ActiveModel {
        id: Set(id),
        version_id: Set(version_id),
        scope_kind: Set(script.scope.kind().as_db().to_owned()),
        owner_id: Set(script.scope.owner_id()),
        slug: Set(script.slug.as_str().to_owned()),
        description: Set(script.description.clone()),
        source: Set(script.source.clone()),
        max_calls: Set(b.max_calls.map(|v| v as i32)),
        max_bytes: Set(b.max_bytes.map(|v| v as i64)),
        wall_clock_ms: Set(b
            .wall_clock
            .map(|d| d.as_millis().min(i32::MAX as u128) as i32)),
        max_pages: Set(b.max_pages.map(|v| v as i32)),
        max_concurrency: Set(b.max_concurrency.map(|v| v as i32)),
        output_schema: Set(script.output_schema.clone()),
        access: Set(crate::store::access_to_str(script.access).to_owned()),
        ..Default::default()
    }
}

fn to_model(
    row: scripts::Model,
    params: Vec<Param>,
    instances: BTreeSet<Slug>,
) -> Result<ScriptDef, StoreError> {
    Ok(ScriptDef {
        scope: Scope::from_owner(row.owner_id),
        slug: parse_slug(&row.slug)?,
        source: row.source,
        params,
        instances,
        budgets: crate::model::Budgets {
            max_calls: row.max_calls.map(|v| v.max(0) as u32),
            max_bytes: row.max_bytes.map(|v| v.max(0) as u64),
            wall_clock: row
                .wall_clock_ms
                .map(|ms| Duration::from_millis(ms.max(0) as u64)),
            max_pages: row.max_pages.map(|v| v.max(0) as u32),
            max_concurrency: row.max_concurrency.map(|v| v.max(0) as u32),
        },
        description: row.description,
        output_schema: row.output_schema,
        access: crate::store::str_to_access(&row.access)?,
        endpoints: Default::default(),
        commands: Default::default(),
        agents: Default::default(),
    })
}

/// Deletes and re-inserts every `script_params` row for `script_id`. A script param's
/// `location` must be [`ParamLocation::Local`] — `script_params` has no `location` column,
/// so any other location would be silently dropped; rejecting it here surfaces the bug at
/// write time instead.
async fn replace_params<C: ConnectionTrait>(
    conn: &C,
    script_id: Uuid,
    params: &[Param],
) -> Result<(), StoreError> {
    script_params::Entity::delete_many()
        .filter(script_params::Column::ScriptId.eq(script_id))
        .exec(conn)
        .await
        .map_err(db_err("script::replace_params"))?;
    for p in params {
        if p.location != ParamLocation::Local {
            return Err(StoreError::Conflict(format!(
                "script param {:?} must use ParamLocation::Local (script_params has no location column)",
                p.name
            )));
        }
        script_params::ActiveModel {
            id: Set(Uuid::new_v4()),
            script_id: Set(script_id),
            name: Set(p.name.clone()),
            data_type: Set(data_type_to_str(p.ty).to_owned()),
            required: Set(p.required),
            default_value: Set(p.default.clone()),
            enum_values: Set(enum_values_to_json(&p.enum_values)),
            position: Set(p.position),
            description: Set(p.description.clone().unwrap_or_default()),
        }
        .insert(conn)
        .await
        .map_err(db_err("script::replace_params"))?;
    }
    Ok(())
}

async fn load_script_params<C: ConnectionTrait>(
    conn: &C,
    script_id: Uuid,
) -> Result<Vec<Param>, StoreError> {
    let rows = script_params::Entity::find()
        .filter(script_params::Column::ScriptId.eq(script_id))
        .order_by_asc(script_params::Column::Position)
        .all(conn)
        .await
        .map_err(db_err("script::load_script_params"))?;
    rows.into_iter()
        .map(|row| {
            Ok(Param {
                name: row.name,
                location: ParamLocation::Local,
                ty: str_to_data_type(&row.data_type)?,
                required: row.required,
                default: row.default_value,
                fixed: None,
                enum_values: json_to_enum_values(row.enum_values, "script_params.enum_values")?,
                description: (!row.description.is_empty()).then_some(row.description),
                position: row.position,
            })
        })
        .collect()
}
