//! `endpoints` façade: an explicit list of items (`endpoint_items`: whole instances and
//! scripts), its aliases, its write ceiling and its folded budget.
//!
//! Every instance and script item and alias target is resolved in the endpoint's own scope
//! (`authz::scope_rules`: the space never lists anything personal); a nested endpoint may also be
//! a space one under a personal endpoint (roadmap 2d). A reference into another user's personal
//! space is "not found". Aliases live in `endpoint_aliases.rs`.

use std::collections::{BTreeMap, BTreeSet};

use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter,
    QueryOrder, Set,
};
use uuid::Uuid;

use crate::authz::scope_rules::Reference;
use crate::entity::{endpoint_items, endpoints};
use crate::model::{AliasTarget, EndpointDef, EndpointItem, Scope, Slug};

use super::conn::{Conn, Writes};
use super::endpoint_budgets::{budgets_to_json, json_to_budgets};
use super::{
    InstanceStore, ScriptStore, StoreError, check_reference, db_err, in_scope, parse_slug,
    slug_taken, str_to_access,
};

#[derive(Clone)]
pub struct EndpointStore<C = DatabaseConnection> {
    db: C,
    w: Writes,
    pub(super) instances: InstanceStore<C>,
}

impl<C: Conn> EndpointStore<C> {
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

    pub(super) fn conn(&self) -> &C {
        &self.db
    }

    pub(super) fn commands(&self) -> super::CommandStore<C> {
        super::CommandStore::new(self.db.clone(), self.instances.clone())
    }

    pub(super) async fn command_id(&self, scope: Scope, slug: &Slug) -> Result<Uuid, StoreError> {
        let commands = self.commands();
        let target = check_reference(
            Reference::SameScope("endpoint", "command"),
            scope,
            commands.scope_of(slug).await?,
        )?;
        commands.id_by_slug(target, slug).await
    }

    fn skills(&self) -> super::SkillStore<C> {
        super::SkillStore::new(self.db.clone())
    }

    pub(super) fn scripts(&self) -> ScriptStore<C> {
        ScriptStore::new(self.db.clone(), self.instances.clone())
    }

    /// Which scope holds `slug`, if any — slugs are unique per kind across every scope, so this
    /// is the one lookup that needs no scope. Authorization starts here.
    pub async fn scope_of(&self, slug: &Slug) -> Result<Option<Scope>, StoreError> {
        Ok(endpoints::Entity::find()
            .filter(endpoints::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("endpoints::scope_of"))?
            .map(|row| Scope::from_owner(row.owner_id)))
    }

    pub async fn get(&self, scope: Scope, slug: &Slug) -> Result<Option<EndpointDef>, StoreError> {
        let Some(row) = endpoints::Entity::find()
            .filter(in_scope(endpoints::Column::OwnerId, scope))
            .filter(endpoints::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("endpoint::get"))?
        else {
            return Ok(None);
        };
        self.assemble(row).await.map(Some)
    }

    pub async fn list_all(&self, scope: Scope) -> Result<Vec<EndpointDef>, StoreError> {
        let rows = endpoints::Entity::find()
            .filter(in_scope(endpoints::Column::OwnerId, scope))
            .order_by_asc(endpoints::Column::Slug)
            .all(&self.db)
            .await
            .map_err(db_err("endpoint::list_all"))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(self.assemble(row).await?);
        }
        Ok(out)
    }

    pub async fn create(&self, endpoint: &EndpointDef) -> Result<(), StoreError> {
        if let Some(existing) = self.scope_of(&endpoint.slug).await? {
            if existing != endpoint.scope {
                return Err(slug_taken("endpoint", &endpoint.slug));
            }
            return Err(StoreError::Conflict(format!(
                "endpoint {:?} already exists",
                endpoint.slug.as_str()
            )));
        }
        super::pending_slug::ensure_not_pending(
            &self.db,
            endpoint.scope,
            super::pending_slug::Held::Object("endpoint"),
            "endpoint",
            &endpoint.slug,
        )
        .await?;
        let id = Uuid::new_v4();
        let txn = self.db.begin().await.map_err(db_err("endpoint::create"))?;
        to_active_model(endpoint, id, self.w.version_id(endpoint.scope)?)?
            .insert(&txn)
            .await
            .map_err(db_err("endpoint::create"))?;
        self.replace_items(&txn, endpoint.scope, id, &endpoint.items)
            .await?;
        self.replace_aliases(&txn, endpoint.scope, id, &endpoint.aliases)
            .await?;
        self.w.bump(&txn, endpoint.scope).await?;
        txn.commit().await.map_err(db_err("endpoint::create"))
    }

    pub async fn update(&self, endpoint: &EndpointDef) -> Result<(), StoreError> {
        let id = self.id_by_slug(endpoint.scope, &endpoint.slug).await?;
        let txn = self.db.begin().await.map_err(db_err("endpoint::update"))?;
        to_active_model(endpoint, id, self.w.version_id(endpoint.scope)?)?
            .update(&txn)
            .await
            .map_err(db_err("endpoint::update"))?;
        self.replace_items(&txn, endpoint.scope, id, &endpoint.items)
            .await?;
        self.replace_aliases(&txn, endpoint.scope, id, &endpoint.aliases)
            .await?;
        self.w.bump(&txn, endpoint.scope).await?;
        txn.commit().await.map_err(db_err("endpoint::update"))
    }

    pub async fn delete(&self, scope: Scope, slug: &Slug) -> Result<(), StoreError> {
        let id = self.id_by_slug(scope, slug).await?;
        let txn = self.db.begin().await.map_err(db_err("endpoint::delete"))?;
        if scope.is_space() {
            super::endpoint_aliases::detach_personal_referrers(&txn, id).await?;
        }
        endpoints::Entity::delete_by_id(id)
            .exec(&txn)
            .await
            .map_err(super::in_use_err(
                "endpoint::delete",
                format!("endpoint {:?}", slug.as_str()),
            ))?;
        self.w.bump(&txn, scope).await?;
        txn.commit().await.map_err(db_err("endpoint::delete"))
    }

    pub(crate) async fn id_by_slug(&self, scope: Scope, slug: &Slug) -> Result<Uuid, StoreError> {
        endpoints::Entity::find()
            .filter(in_scope(endpoints::Column::OwnerId, scope))
            .filter(endpoints::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("endpoint::id_by_slug"))?
            .map(|r| r.id)
            .ok_or(StoreError::NotFound)
    }

    async fn assemble(&self, row: endpoints::Model) -> Result<EndpointDef, StoreError> {
        let id = row.id;
        let items = self.load_items(id).await?;
        let aliases = self.load_aliases(id).await?;
        to_model(row, items, aliases)
    }

    async fn load_items(&self, endpoint_id: Uuid) -> Result<Vec<EndpointItem>, StoreError> {
        let rows = endpoint_items::Entity::find()
            .filter(endpoint_items::Column::EndpointId.eq(endpoint_id))
            .order_by_asc(endpoint_items::Column::Position)
            .all(&self.db)
            .await
            .map_err(db_err("endpoint::load_items"))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(
                match (
                    row.kind.as_str(),
                    row.instance_id,
                    row.script_id,
                    row.nested_endpoint_id,
                    row.command_id,
                ) {
                    ("instance", Some(id), None, None, None) => {
                        EndpointItem::Instance(self.instances.slug_by_id(id).await?)
                    }
                    ("script", None, Some(id), None, None) => {
                        EndpointItem::Script(self.scripts().slug_by_id(id).await?)
                    }
                    ("endpoint", None, None, Some(id), None) => {
                        EndpointItem::Endpoint(self.endpoint_slug_by_id(id).await?)
                    }
                    ("command", None, None, None, Some(id)) => {
                        EndpointItem::Command(self.commands().slug_by_id(id).await?)
                    }
                    ("skill", None, None, None, None) => match row.skill_id {
                        Some(id) => EndpointItem::Skill(self.skills().slug_by_id(id).await?),
                        None => {
                            return Err(StoreError::Malformed(
                                "endpoint_items: a skill item without skill_id".into(),
                            ));
                        }
                    },
                    (kind, ..) => {
                        return Err(StoreError::Malformed(format!(
                            "endpoint_items.kind: unsupported value {kind:?}"
                        )));
                    }
                },
            );
        }
        Ok(out)
    }

    pub(super) async fn instance_id(&self, scope: Scope, slug: &Slug) -> Result<Uuid, StoreError> {
        let target = check_reference(
            Reference::SameScope("endpoint", "instance"),
            scope,
            self.instances.scope_of(slug).await?,
        )?;
        self.instances.id_by_slug(target, slug).await
    }

    pub(super) async fn script_id(&self, scope: Scope, slug: &Slug) -> Result<Uuid, StoreError> {
        let scripts = self.scripts();
        let target = check_reference(
            Reference::SameScope("endpoint", "script"),
            scope,
            scripts.scope_of(slug).await?,
        )?;
        scripts.id_by_slug(target, slug).await
    }

    async fn replace_items<K: ConnectionTrait>(
        &self,
        conn: &K,
        scope: Scope,
        endpoint_id: Uuid,
        items: &[EndpointItem],
    ) -> Result<(), StoreError> {
        endpoint_items::Entity::delete_many()
            .filter(endpoint_items::Column::EndpointId.eq(endpoint_id))
            .exec(conn)
            .await
            .map_err(db_err("endpoint::replace_items"))?;
        let mut seen = BTreeSet::new();
        for (position, item) in items.iter().enumerate() {
            if !seen.insert(item) {
                return Err(StoreError::Conflict(format!(
                    "endpoint item {item:?} is listed twice"
                )));
            }
            let (mut command_id, mut skill_id) = (None, None);
            let (kind, instance_id, script_id, nested) = match item {
                EndpointItem::Instance(slug) => (
                    "instance",
                    Some(self.instance_id(scope, slug).await?),
                    None,
                    None,
                ),
                EndpointItem::Script(slug) => (
                    "script",
                    None,
                    Some(self.script_id(scope, slug).await?),
                    None,
                ),
                EndpointItem::Command(slug) => {
                    command_id = Some(self.command_id(scope, slug).await?);
                    ("command", None, None, None)
                }
                EndpointItem::Skill(slug) => {
                    let skills = self.skills();
                    let target = check_reference(
                        Reference::SameScope("endpoint", "skill"),
                        scope,
                        skills.scope_of(slug).await?,
                    )?;
                    skill_id = Some(skills.id_by_slug(target, slug).await?);
                    ("skill", None, None, None)
                }
                EndpointItem::Endpoint(slug) => {
                    let id = self.nested_id(conn, scope, slug).await?;
                    if id == endpoint_id {
                        return Err(StoreError::Conflict(format!(
                            "endpoint {:?} cannot nest itself",
                            slug.as_str()
                        )));
                    }
                    ("endpoint", None, None, Some(id))
                }
            };
            endpoint_items::ActiveModel {
                id: Set(Uuid::new_v4()),
                endpoint_id: Set(endpoint_id),
                position: Set(position as i32),
                kind: Set(kind.to_owned()),
                instance_id: Set(instance_id),
                script_id: Set(script_id),
                nested_endpoint_id: Set(nested),
                command_id: Set(command_id),
                skill_id: Set(skill_id),
            }
            .insert(conn)
            .await
            .map_err(db_err("endpoint::replace_items"))?;
        }
        Ok(())
    }
}

fn to_active_model(
    endpoint: &EndpointDef,
    id: Uuid,
    version_id: Option<Uuid>,
) -> Result<endpoints::ActiveModel, StoreError> {
    Ok(endpoints::ActiveModel {
        id: Set(id),
        version_id: Set(version_id),
        scope_kind: Set(endpoint.scope.kind().as_db().to_owned()),
        owner_id: Set(endpoint.scope.owner_id()),
        slug: Set(endpoint.slug.as_str().to_owned()),
        write_ceiling: Set(endpoint.write_ceiling.as_str().to_owned()),
        budgets: Set(budgets_to_json(&endpoint.budgets)),
        instructions: Set(endpoint.instructions.clone()),
        enabled: Set(endpoint.enabled),
        ..Default::default()
    })
}

fn to_model(
    row: endpoints::Model,
    items: Vec<EndpointItem>,
    aliases: BTreeMap<String, AliasTarget>,
) -> Result<EndpointDef, StoreError> {
    Ok(EndpointDef {
        scope: Scope::from_owner(row.owner_id),
        slug: parse_slug(&row.slug)?,
        items,
        write_ceiling: str_to_access(&row.write_ceiling)?,
        budgets: json_to_budgets(&row.budgets)?,
        instructions: row.instructions,
        enabled: row.enabled,
        aliases,
    })
}
