//! `skills` and `agents` façades (roadmap Fáze 7). Both rows are a scope, a slug, the version a
//! space row came from and the whole definition as `spec` (`agent::spec`), so one set of raw-SQL
//! helpers serves both. An agent's references are kept in `agent_skills`, `agent_endpoints`
//! and `agent_setup_instances` only for `RESTRICT` (an object an agent uses cannot be deleted),
//! each checked by `authz::scope_rules` on write: skills and setup instances of the agent's own
//! scope, endpoints of it or (from a personal agent) the space.

use sea_orm::ConnectionTrait;
use uuid::Uuid;

use crate::agent::{AgentDef, AgentSpec, SkillDef, SkillSpec};
use crate::authz::scope_rules::Reference;
use crate::model::{Scope, Slug};

use super::conn::{Conn, Writes};
use super::spec_rows::Rows;
use super::stmt;
use super::{EndpointStore, InstanceStore, StoreError, check_reference, db_err, parse_slug};

fn malformed(kind: &str) -> impl Fn(serde_json::Error) -> StoreError + '_ {
    move |e| StoreError::Malformed(format!("{kind}.spec: {e}"))
}

#[derive(Clone)]
pub struct SkillStore<C> {
    rows: Rows<C>,
    w: Writes,
}

impl<C: Conn> SkillStore<C> {
    pub fn new(db: C) -> Self {
        Self {
            rows: Rows {
                db,
                table: "skills",
                kind: "skill",
            },
            w: Writes::default(),
        }
    }

    pub(crate) fn with_writes(mut self, w: Writes) -> Self {
        self.w = w;
        self
    }

    pub async fn scope_of(&self, slug: &Slug) -> Result<Option<Scope>, StoreError> {
        self.rows.scope_of(slug).await
    }

    pub async fn get(&self, scope: Scope, slug: &Slug) -> Result<Option<SkillDef>, StoreError> {
        let Some((_, spec)) = self.rows.get(scope, slug).await? else {
            return Ok(None);
        };
        let spec: SkillSpec = serde_json::from_value(spec).map_err(malformed("skills"))?;
        Ok(Some(SkillDef {
            scope,
            slug: slug.clone(),
            spec,
        }))
    }

    pub async fn list_all(&self, scope: Scope) -> Result<Vec<SkillDef>, StoreError> {
        let mut out = Vec::new();
        for (slug, spec) in self.rows.list(scope).await? {
            let spec = serde_json::from_value(spec).map_err(malformed("skills"))?;
            out.push(SkillDef { scope, slug, spec });
        }
        Ok(out)
    }

    pub async fn put(&self, skill: &SkillDef, create: bool) -> Result<(), StoreError> {
        let spec = serde_json::to_value(&skill.spec).map_err(malformed("skills"))?;
        let txn = self.rows.db.begin().await.map_err(db_err("skill::put"))?;
        self.rows
            .write(&txn, &self.w, skill.scope, &skill.slug, spec, create)
            .await?;
        self.w.bump(&txn, skill.scope).await?;
        txn.commit().await.map_err(db_err("skill::put"))
    }

    pub async fn delete(&self, scope: Scope, slug: &Slug) -> Result<(), StoreError> {
        self.rows.delete(&self.w, scope, slug).await
    }

    pub(crate) async fn id_by_slug(&self, scope: Scope, slug: &Slug) -> Result<Uuid, StoreError> {
        Ok(self
            .rows
            .get(scope, slug)
            .await?
            .ok_or(StoreError::NotFound)?
            .0)
    }

    pub(crate) async fn slug_by_id(&self, id: Uuid) -> Result<Slug, StoreError> {
        self.rows.slug_by_id(id).await
    }
}

#[derive(Clone)]
pub struct AgentStore<C> {
    rows: Rows<C>,
    w: Writes,
    skills: SkillStore<C>,
    endpoints: EndpointStore<C>,
    instances: InstanceStore<C>,
}

impl<C: Conn> AgentStore<C> {
    pub fn new(
        db: C,
        skills: SkillStore<C>,
        endpoints: EndpointStore<C>,
        instances: InstanceStore<C>,
    ) -> Self {
        Self {
            rows: Rows {
                db,
                table: "agents",
                kind: "agent",
            },
            w: Writes::default(),
            skills,
            endpoints,
            instances,
        }
    }

    pub(crate) fn with_writes(mut self, w: Writes) -> Self {
        self.w = w;
        self
    }

    pub async fn scope_of(&self, slug: &Slug) -> Result<Option<Scope>, StoreError> {
        self.rows.scope_of(slug).await
    }

    pub async fn get(&self, scope: Scope, slug: &Slug) -> Result<Option<AgentDef>, StoreError> {
        let Some((_, spec)) = self.rows.get(scope, slug).await? else {
            return Ok(None);
        };
        let spec: AgentSpec = serde_json::from_value(spec).map_err(malformed("agents"))?;
        Ok(Some(AgentDef {
            scope,
            slug: slug.clone(),
            spec,
        }))
    }

    pub async fn list_all(&self, scope: Scope) -> Result<Vec<AgentDef>, StoreError> {
        let mut out = Vec::new();
        for (slug, spec) in self.rows.list(scope).await? {
            let spec = serde_json::from_value(spec).map_err(malformed("agents"))?;
            out.push(AgentDef { scope, slug, spec });
        }
        Ok(out)
    }

    pub(crate) async fn id_by_slug(&self, scope: Scope, slug: &Slug) -> Result<Uuid, StoreError> {
        Ok(self
            .rows
            .get(scope, slug)
            .await?
            .ok_or(StoreError::NotFound)?
            .0)
    }

    pub(crate) async fn slug_by_id(&self, id: Uuid) -> Result<Slug, StoreError> {
        self.rows.slug_by_id(id).await
    }

    pub async fn put(&self, agent: &AgentDef, create: bool) -> Result<(), StoreError> {
        let spec = serde_json::to_value(&agent.spec).map_err(malformed("agents"))?;
        let txn = self.rows.db.begin().await.map_err(db_err("agent::put"))?;
        let id = self
            .rows
            .write(&txn, &self.w, agent.scope, &agent.slug, spec, create)
            .await?;
        for table in ["agent_skills", "agent_endpoints", "agent_setup_instances"] {
            txn.execute(stmt(
                &format!("DELETE FROM {table} WHERE agent_id = $1"),
                vec![id.into()],
            ))
            .await
            .map_err(db_err("agent::put"))?;
        }
        let scope = agent.scope;
        for s in &agent.spec.skills {
            let s = parse_slug(s)?;
            let target = check_reference(
                Reference::SameScope("agent", "skill"),
                scope,
                self.skills.scope_of(&s).await?,
            )?;
            let sid = self.skills.id_by_slug(target, &s).await?;
            link(&txn, "agent_skills", "skill_id", id, sid).await?;
        }
        for e in &agent.spec.endpoints {
            let e = parse_slug(e)?;
            let target = check_reference(
                Reference::Endpoint("agent"),
                scope,
                self.endpoints.scope_of(&e).await?,
            )?;
            let eid = self.endpoints.id_by_slug(target, &e).await?;
            link(&txn, "agent_endpoints", "endpoint_id", id, eid).await?;
        }
        for i in crate::model::setup::setup_instances(&agent.spec.setup) {
            let i = parse_slug(&i)?;
            let target = check_reference(
                Reference::SameScope("agent", "instance"),
                scope,
                self.instances.scope_of(&i).await?,
            )?;
            let iid = self.instances.id_by_slug(target, &i).await?;
            link(&txn, "agent_setup_instances", "instance_id", id, iid).await?;
        }
        self.w.bump(&txn, agent.scope).await?;
        txn.commit().await.map_err(db_err("agent::put"))
    }

    pub async fn delete(&self, scope: Scope, slug: &Slug) -> Result<(), StoreError> {
        self.rows.delete(&self.w, scope, slug).await
    }
}

async fn link<K: ConnectionTrait>(
    conn: &K,
    table: &str,
    column: &str,
    agent: Uuid,
    target: Uuid,
) -> Result<(), StoreError> {
    conn.execute(stmt(
        &format!("INSERT INTO {table} (agent_id, {column}) VALUES ($1, $2) ON CONFLICT DO NOTHING"),
        vec![agent.into(), target.into()],
    ))
    .await
    .map_err(db_err("agent::link"))?;
    Ok(())
}
