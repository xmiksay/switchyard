//! What backs a tagged object (issue #53): its live row, or — for a versioned definition — a
//! pending version (an api_call's is its service's). [`TagStore::assign`](super::TagStore) locks
//! it so a concurrent delete cannot leave orphan tags; `forget_unbacked` sweeps the tags of
//! touched definitions nothing backs any more.

use sea_orm::ConnectionTrait;

use crate::model::TagKind;

use super::spec_rows::stmt;
use super::{StoreError, db_err};

/// Every taggable kind's live table and its `object_key` expression (`t` is the table), as
/// `model::var_key` and the m0020/m0021 forget triggers key it.
const LIVE: &[(TagKind, &str, &str)] = &[
    (TagKind::Service, "services", "t.slug"),
    (TagKind::ApiCall, "api_calls", "t.slug"),
    (TagKind::Instance, "instances", "t.slug"),
    (TagKind::Authorization, "authorizations", "t.slug"),
    (TagKind::ExternalApp, "external_apps", "t.slug"),
    (TagKind::Script, "scripts", "t.slug"),
    (TagKind::Command, "commands", "t.slug"),
    (TagKind::Agent, "agents", "t.slug"),
    (TagKind::Skill, "skills", "t.slug"),
    (TagKind::Endpoint, "endpoints", "t.slug"),
    (TagKind::Hook, "hooks", "t.slug"),
    (TagKind::Schedule, "schedules", "t.slug"),
    (TagKind::Runner, "runners", "t.id::text"),
    (TagKind::Token, "service_tokens", "t.id::text"),
    (TagKind::Plugin, "plugins", "t.slug"),
    (
        TagKind::Var,
        "scope_vars",
        "CASE WHEN t.owner_id IS NULL THEN 'space:' || t.name \
         ELSE 'user:' || t.owner_id::text || ':' || t.name END",
    ),
];

/// The kinds a space object of which may exist only as a pending version.
fn versioned(kind: TagKind) -> bool {
    kind == TagKind::ApiCall || kind.as_str().parse::<crate::model::ObjectKind>().is_ok()
}

/// The pending versions that back `(kind, key)`, `kind`/`key` being SQL expressions.
fn pending_where(kind: &str, key: &str) -> String {
    format!(
        "v.status = 'pending' AND CASE WHEN {kind} = 'api_call' \
             THEN v.kind = 'service' AND v.content -> 'api_calls' ? {key} \
             ELSE v.kind = {kind} AND v.slug = {key} END"
    )
}

/// Share-locks what backs `(kind, key)` inside the caller's transaction, so a delete of it
/// waits for the transaction (and its trigger or `forget_unbacked` then sees the new tags) or
/// committed first (and this answers `NotFound`).
pub(super) async fn lock_object<K: ConnectionTrait>(
    txn: &K,
    kind: TagKind,
    key: &str,
) -> Result<(), StoreError> {
    let ctx = "tag::lock_object";
    let Some((_, table, expr)) = LIVE.iter().find(|(k, _, _)| *k == kind) else {
        return Err(StoreError::NotFound);
    };
    let live = txn
        .query_one(stmt(
            &format!("SELECT 1 AS one FROM {table} t WHERE {expr} = $1 FOR SHARE"),
            vec![key.into()],
        ))
        .await
        .map_err(db_err(ctx))?;
    if live.is_some() {
        return Ok(());
    }
    if versioned(kind) {
        let pending = txn
            .query_one(stmt(
                &format!(
                    "SELECT 1 AS one FROM versions v WHERE {} LIMIT 1 FOR SHARE",
                    pending_where("$1", "$2")
                ),
                vec![kind.as_str().into(), key.into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        if pending.is_some() {
            return Ok(());
        }
    }
    Err(StoreError::NotFound)
}

/// `$1`/`$2`: the touched `(kind, slug)` pairs; `$3`: whether to sweep api_calls too.
pub(super) fn forget_unbacked_sql() -> String {
    let live: String = LIVE
        .iter()
        .filter(|(kind, _, _)| versioned(*kind))
        .map(|(kind, table, expr)| {
            format!(
                "WHEN '{}' THEN EXISTS (SELECT 1 FROM {table} t WHERE {expr} = o.object_key) ",
                kind.as_str()
            )
        })
        .collect();
    format!(
        "DELETE FROM object_tags o \
         WHERE ((o.kind, o.object_key) IN \
                (SELECT k, s FROM unnest($1::text[], $2::text[]) AS x(k, s)) \
                OR ($3 AND o.kind = 'api_call')) \
           AND NOT CASE o.kind {live}ELSE TRUE END \
           AND NOT EXISTS (SELECT 1 FROM versions v WHERE {})",
        pending_where("o.kind", "o.object_key")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_a_live_table_and_only_definitions_are_versioned() {
        for kind in TagKind::ALL {
            assert!(LIVE.iter().any(|(k, _, _)| *k == kind), "{kind}");
        }
        let versioned: Vec<_> = TagKind::ALL.into_iter().filter(|k| versioned(*k)).collect();
        assert_eq!(versioned.len(), 10, "{versioned:?}");
        for k in [
            TagKind::Hook,
            TagKind::Runner,
            TagKind::Plugin,
            TagKind::Var,
        ] {
            assert!(!versioned.contains(&k), "{k}");
        }
    }

    #[test]
    fn the_sweep_checks_only_definition_tables() {
        let sql = forget_unbacked_sql();
        assert!(sql.contains("FROM endpoints t"), "{sql}");
        assert!(!sql.contains("FROM runners t"), "{sql}");
        assert!(sql.contains("unnest($1::text[], $2::text[])"), "{sql}");
    }
}
