//! A script's `endpoint()` manifest (`script_endpoints`, roadmap 2d) — split from `script.rs` to
//! keep it under the line cap. A space script names only space endpoints; a personal one its
//! owner's or space ones (`authz::scope_rules::Reference::Endpoint`).

use std::collections::BTreeSet;

use sea_orm::{ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, Set};
use uuid::Uuid;

use crate::authz::scope_rules::Reference;
use crate::entity::{endpoints, script_endpoints};
use crate::model::{Scope, Slug};

use super::conn::Conn;
use super::{ScriptStore, StoreError, check_reference, db_err, parse_slug};

impl<C: Conn> ScriptStore<C> {
    pub(super) async fn load_endpoints(
        &self,
        script_id: Uuid,
    ) -> Result<BTreeSet<Slug>, StoreError> {
        let rows = script_endpoints::Entity::find()
            .filter(script_endpoints::Column::ScriptId.eq(script_id))
            .all(self.conn())
            .await
            .map_err(db_err("script::load_endpoints"))?;
        let mut out = BTreeSet::new();
        for row in rows {
            let endpoint = endpoints::Entity::find_by_id(row.endpoint_id)
                .one(self.conn())
                .await
                .map_err(db_err("script::load_endpoints"))?
                .ok_or(StoreError::NotFound)?;
            out.insert(parse_slug(&endpoint.slug)?);
        }
        Ok(out)
    }

    pub(super) async fn replace_endpoints<K: ConnectionTrait>(
        &self,
        conn: &K,
        scope: Scope,
        script_id: Uuid,
        manifest: &BTreeSet<Slug>,
    ) -> Result<(), StoreError> {
        script_endpoints::Entity::delete_many()
            .filter(script_endpoints::Column::ScriptId.eq(script_id))
            .exec(conn)
            .await
            .map_err(db_err("script::replace_endpoints"))?;
        for slug in manifest {
            let endpoint_id =
                endpoint_ref(conn, Reference::Endpoint("script"), scope, slug).await?;
            script_endpoints::ActiveModel {
                script_id: Set(script_id),
                endpoint_id: Set(endpoint_id),
            }
            .insert(conn)
            .await
            .map_err(db_err("script::replace_endpoints"))?;
        }
        Ok(())
    }
}

/// The id of endpoint `slug` as referenced from an object in `scope`, by the scope rules: another
/// user's endpoint (or none) is "not found", a space object naming a personal one a conflict.
pub(super) async fn endpoint_ref<K: ConnectionTrait>(
    conn: &K,
    kind: Reference,
    scope: Scope,
    slug: &Slug,
) -> Result<Uuid, StoreError> {
    let row = endpoints::Entity::find()
        .filter(endpoints::Column::Slug.eq(slug.as_str()))
        .one(conn)
        .await
        .map_err(db_err("endpoint_ref"))?;
    let target = row.as_ref().map(|r| Scope::from_owner(r.owner_id));
    check_reference(kind, scope, target)?;
    row.map(|r| r.id).ok_or(StoreError::NotFound)
}
