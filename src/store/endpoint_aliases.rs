//! An endpoint's aliases and its nested-endpoint references — split from `endpoint.rs` to keep
//! it under the line cap.

use std::collections::BTreeMap;

use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseBackend, EntityTrait, QueryFilter, Set,
    Statement,
};
use uuid::Uuid;

use crate::authz::scope_rules::Reference;
use crate::entity::{endpoint_aliases, endpoints, instances};
use crate::model::{AliasTarget, Scope, Slug};

use super::conn::Conn;
use super::{ApiCallStore, EndpointStore, StoreError, db_err, parse_slug};

impl<C: Conn> EndpointStore<C> {
    pub(super) async fn load_aliases(
        &self,
        endpoint_id: Uuid,
    ) -> Result<BTreeMap<String, AliasTarget>, StoreError> {
        let rows = endpoint_aliases::Entity::find()
            .filter(endpoint_aliases::Column::EndpointId.eq(endpoint_id))
            .all(self.conn())
            .await
            .map_err(db_err("endpoint::load_aliases"))?;
        let api_calls = ApiCallStore::new(self.conn().clone());
        let mut out = BTreeMap::new();
        for r in rows {
            let target = match (
                r.target_kind.as_str(),
                r.instance_id,
                r.api_call_id,
                r.script_id,
                r.nested_endpoint_id,
            ) {
                ("command", None, None, None, None) => match r.command_id {
                    Some(id) => AliasTarget::Command(self.commands().slug_by_id(id).await?),
                    None => {
                        return Err(StoreError::Malformed(
                            "endpoint_aliases: a command alias without command_id".into(),
                        ));
                    }
                },
                ("method", Some(instance), Some(api_call), None, None) => AliasTarget::Method {
                    instance: self.instances.slug_by_id(instance).await?,
                    method: api_calls.slug_by_id(api_call).await?,
                },
                ("script", None, None, Some(script), None) => {
                    AliasTarget::Script(self.scripts().slug_by_id(script).await?)
                }
                ("endpoint_tool", None, None, None, Some(nested)) => AliasTarget::EndpointTool {
                    endpoint: self.endpoint_slug_by_id(nested).await?,
                    tool: r.tool.clone().unwrap_or_default(),
                },
                (other, ..) => {
                    return Err(StoreError::Malformed(format!(
                        "endpoint_aliases.target_kind: unrecognised value {other:?}"
                    )));
                }
            };
            out.insert(r.alias, target);
        }
        Ok(out)
    }

    pub(super) async fn replace_aliases<K: ConnectionTrait>(
        &self,
        conn: &K,
        scope: Scope,
        endpoint_id: Uuid,
        aliases: &BTreeMap<String, AliasTarget>,
    ) -> Result<(), StoreError> {
        endpoint_aliases::Entity::delete_many()
            .filter(endpoint_aliases::Column::EndpointId.eq(endpoint_id))
            .exec(conn)
            .await
            .map_err(db_err("endpoint::replace_aliases"))?;
        for (alias, target) in aliases {
            let mut row = endpoint_aliases::ActiveModel {
                id: Set(Uuid::new_v4()),
                endpoint_id: Set(endpoint_id),
                alias: Set(alias.clone()),
                instance_id: Set(None),
                api_call_id: Set(None),
                script_id: Set(None),
                nested_endpoint_id: Set(None),
                tool: Set(None),
                command_id: Set(None),
                target_kind: Set(String::new()),
            };
            match target {
                AliasTarget::Method { instance, method } => {
                    let no_method = || {
                        StoreError::Conflict(format!(
                            "alias {alias:?}: instance {:?} has no method {:?}",
                            instance.as_str(),
                            method.as_str()
                        ))
                    };
                    let instance_id = self.instance_id(scope, instance).await?;
                    // A broken instance (its service was deleted) has no methods at all.
                    let service_id = instances::Entity::find_by_id(instance_id)
                        .one(self.conn())
                        .await
                        .map_err(db_err("endpoint::replace_aliases"))?
                        .ok_or(StoreError::NotFound)?
                        .service_id
                        .ok_or_else(no_method)?;
                    let api_call_id = ApiCallStore::new(self.conn().clone())
                        .id_on_service(service_id, method)
                        .await
                        .map_err(|e| match e {
                            StoreError::NotFound => no_method(),
                            e => e,
                        })?;
                    row.target_kind = Set("method".to_owned());
                    row.instance_id = Set(Some(instance_id));
                    row.api_call_id = Set(Some(api_call_id));
                }
                AliasTarget::Script(slug) => {
                    row.target_kind = Set("script".to_owned());
                    row.script_id = Set(Some(self.script_id(scope, slug).await?));
                }
                AliasTarget::Command(slug) => {
                    row.target_kind = Set("command".to_owned());
                    row.command_id = Set(Some(self.command_id(scope, slug).await?));
                }
                AliasTarget::EndpointTool { endpoint, tool } => {
                    row.target_kind = Set("endpoint_tool".to_owned());
                    row.nested_endpoint_id =
                        Set(Some(self.nested_id(conn, scope, endpoint).await?));
                    row.tool = Set(Some(tool.clone()));
                }
            }
            row.insert(conn)
                .await
                .map_err(db_err("endpoint::replace_aliases"))?;
        }
        Ok(())
    }

    /// The id of nested endpoint `slug`, as an item or alias of an endpoint in `scope`.
    pub(super) async fn nested_id<K: ConnectionTrait>(
        &self,
        conn: &K,
        scope: Scope,
        slug: &Slug,
    ) -> Result<Uuid, StoreError> {
        super::script_endpoints::endpoint_ref(conn, Reference::Endpoint("endpoint"), scope, slug)
            .await
    }

    pub(super) async fn endpoint_slug_by_id(&self, id: Uuid) -> Result<Slug, StoreError> {
        let row = endpoints::Entity::find_by_id(id)
            .one(self.conn())
            .await
            .map_err(db_err("endpoint::endpoint_slug_by_id"))?
            .ok_or(StoreError::NotFound)?;
        parse_slug(&row.slug)
    }
}

/// Before a space endpoint goes, the personal items, aliases and manifests naming it go too: a
/// personal endpoint or script narrows, it never blocks the space (roadmap 2d). A space
/// referrer still blocks the delete (`NO ACTION`), which approval reports.
pub(super) async fn detach_personal_referrers<K: ConnectionTrait>(
    conn: &K,
    endpoint_id: Uuid,
) -> Result<(), StoreError> {
    for sql in [
        "DELETE FROM endpoint_items i USING endpoints e \
         WHERE i.nested_endpoint_id = $1 AND e.id = i.endpoint_id AND e.owner_id IS NOT NULL",
        "DELETE FROM endpoint_aliases a USING endpoints e \
         WHERE a.nested_endpoint_id = $1 AND e.id = a.endpoint_id AND e.owner_id IS NOT NULL",
        "DELETE FROM script_endpoints m USING scripts s \
         WHERE m.endpoint_id = $1 AND s.id = m.script_id AND s.owner_id IS NOT NULL",
    ] {
        conn.execute(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            sql,
            [endpoint_id.into()],
        ))
        .await
        .map_err(db_err("endpoint::detach_personal_referrers"))?;
    }
    Ok(())
}
