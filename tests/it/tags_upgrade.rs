//! Issue #53, the upgrade: m0020 turns the implicit tag vocabulary into the store and the
//! api_call/script memberships into `object_tags`; and an approved version whose content still
//! holds `tags` (written before the change) keeps its hash — the content is hashed as stored —
//! reads, and is superseded like any other.

use crate::api_support::{admin, setup};
use crate::common::{ScratchDb, versions};
use crate::trigger_support;

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use sea_orm_migration::MigratorTrait;
use serde_json::{Value, json};

use switchyard::migration::Migrator;
use switchyard::model::{
    Access, ApiCall, ObjectKind, Origin, Pagination, Scope, ScriptDef, Service, TagKind,
};
use switchyard::store::Stores;
use switchyard::versioning;
use switchyard::versioning::hash::version_hash;

fn service(scope: Scope, name: &str) -> Service {
    let base_url: url::Url = format!("https://{name}.example.com/").parse().unwrap();
    Service {
        scope,
        slug: name.parse().unwrap(),
        base_url: base_url.clone(),
        origin_allowlist: [Origin::of(&base_url).unwrap()].into(),
        default_headers: Default::default(),
        timeout_ms: 5_000,
        max_concurrency: 4,
        rate_limit_per_min: None,
        max_response_bytes: 1_000_000,
    }
}

fn call(scope: Scope, service: &Service, name: &str) -> ApiCall {
    ApiCall {
        scope,
        slug: name.parse().unwrap(),
        service_slug: service.slug.clone(),
        method: http::Method::GET,
        path_template: "/things".to_owned(),
        query_fixed: Default::default(),
        body_template: None,
        access: Access::Read,
        idempotent: true,
        projection: None,
        pagination: Pagination::None,
        timeout_ms: None,
        max_response_bytes: None,
        params: vec![],
        description: None,
    }
}

fn script(scope: Scope, name: &str) -> ScriptDef {
    trigger_support::script(scope, name, "1", &[], &[])
}

#[tokio::test]
async fn m0020_moves_old_tags_into_the_store() -> Result<()> {
    let db = ScratchDb::create().await?;
    // A scratch database is a copy of the migrated template: step back to before m0020.
    // Relative to the end, so a later migration does not move the target.
    let after_m0019 = (Migrator::migrations().len() - 19) as u32;
    Migrator::down(&db.conn, Some(after_m0019))
        .await
        .context("down to m0019 (before m0020 and later)")?;
    let stores = Stores::for_tests(db.conn.clone());
    let scope = Scope::User(db.create_user().await?);
    let svc = service(scope, "old-svc");
    stores.service().create(&svc).await?;
    stores
        .api_call()
        .create(&call(scope, &svc, "old-call"))
        .await?;
    stores.script().create(&script(scope, "old-script")).await?;
    db.conn
        .execute_unprepared(
            "INSERT INTO tags (name) VALUES ('legacy'), ('unused');
             INSERT INTO api_call_tags (api_call_id, tag_id)
                SELECT a.id, t.id FROM api_calls a, tags t
                WHERE a.slug = 'old-call' AND t.name = 'legacy';
             INSERT INTO script_tags (script_id, tag_id)
                SELECT s.id, t.id FROM scripts s, tags t
                WHERE s.slug = 'old-script' AND t.name = 'legacy';",
        )
        .await?;
    Migrator::up(&db.conn, None).await.context("m0020")?;

    let store = stores.tag().list().await?;
    let slugs: Vec<&str> = store.iter().map(|t| t.slug.as_str()).collect();
    assert_eq!(slugs, ["legacy", "unused"]);
    let legacy = &store[0];
    assert_eq!(
        (legacy.name.as_str(), legacy.description.as_str()),
        ("legacy", "")
    );
    assert!(legacy.color.is_none(), "the default colour");
    let tags = stores.tag();
    assert_eq!(
        tags.of_object(TagKind::ApiCall, "old-call").await?,
        ["legacy"]
    );
    assert_eq!(
        tags.of_object(TagKind::Script, "old-script").await?,
        ["legacy"]
    );
    db.teardown().await
}

/// What a version approved before issue #53 looks like: its content carries `tags`, and its
/// stored hash covers them.
async fn age(db: &ScratchDb, kind: ObjectKind, slug: &str, content: &Value) -> Result<String> {
    let hash = version_hash(kind, slug, false, content, &BTreeMap::new());
    db.conn
        .execute(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE versions SET content = $1, hash = $2 \
             WHERE kind = $3 AND slug = $4 AND status = 'approved'",
            [
                content.clone().into(),
                hash.clone().into(),
                kind.as_str().into(),
                slug.into(),
            ],
        ))
        .await?;
    Ok(hash)
}

async fn approved_content(db: &ScratchDb, kind: ObjectKind, slug: &str) -> Result<Value> {
    let row = db
        .conn
        .query_one(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT content FROM versions WHERE kind = $1 AND slug = $2 AND status = 'approved'",
            [kind.as_str().into(), slug.into()],
        ))
        .await?
        .context("the approved version")?;
    Ok(row.try_get("", "content")?)
}

#[tokio::test]
async fn an_approved_version_with_tags_in_its_content_keeps_its_hash() -> Result<()> {
    let h = setup().await?;
    let svc = service(Scope::Space, "aged-svc");
    versions::put(
        &h.stores,
        h.admin_id,
        vec![
            versions::service(&svc, &[call(Scope::Space, &svc, "aged-call")]),
            versions::script(&script(Scope::Space, "aged-script")),
        ],
    )
    .await?;
    let mut svc_content = approved_content(&h.db, ObjectKind::Service, "aged-svc").await?;
    svc_content["api_calls"]["aged-call"]["tags"] = json!(["legacy"]);
    let mut script_content = approved_content(&h.db, ObjectKind::Script, "aged-script").await?;
    script_content["tags"] = json!(["legacy"]);
    let svc_hash = age(&h.db, ObjectKind::Service, "aged-svc", &svc_content).await?;
    age(&h.db, ObjectKind::Script, "aged-script", &script_content).await?;
    // `tags` was in the hash: the same content without it hashes differently.
    let mut without = svc_content.clone();
    without["api_calls"]["aged-call"]
        .as_object_mut()
        .context("api_call")?
        .remove("tags");
    let bare = version_hash(
        ObjectKind::Service,
        "aged-svc",
        false,
        &without,
        &BTreeMap::new(),
    );
    assert_ne!(svc_hash, bare);

    // An unrelated change re-hashes every head from its stored content: the aged versions match
    // their hashes, so nothing of theirs is re-pinned into the change set.
    versions::propose(
        &h.stores,
        h.admin_id,
        vec![versions::script(&script(Scope::Space, "fresh"))],
    )
    .await?;
    let sets = versioning::change_sets(&h.stores).await?;
    let touched: Vec<String> = sets
        .iter()
        .flat_map(|s| s.entries.iter().map(|e| e.pending.slug.as_str().to_owned()))
        .collect();
    assert_eq!(touched, ["fresh"]);
    versions::approve_all(&h.stores, h.admin_id).await?;

    // The aged versions still read, without their old `tags`.
    for path in [
        "/api/services/aged-svc",
        "/api/api_calls/aged-call",
        "/api/scripts/aged-script",
    ] {
        let (status, body) = admin(&h, Method::GET, path, None).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body:?}");
        assert_eq!(body["tags"], json!([]), "{path}");
    }
    // And a new version supersedes one like any other; its content has no `tags`.
    let mut edited = script(Scope::Space, "aged-script");
    edited.source = "2".to_owned();
    versions::put(&h.stores, h.admin_id, vec![versions::script(&edited)]).await?;
    let now = approved_content(&h.db, ObjectKind::Script, "aged-script").await?;
    assert_eq!(now["source"], json!("2"));
    assert!(now.get("tags").is_none(), "{now}");
    h.db.teardown().await
}

/// An aged version whose content holds `"tags": []` is the same definition as a fresh save of
/// it: a no-op re-save and a re-import of the same pack propose nothing (no churn after the
/// upgrade).
#[tokio::test]
async fn a_no_op_resave_or_reimport_of_an_aged_version_proposes_nothing() -> Result<()> {
    let h = setup().await?;
    let svc = service(Scope::Space, "churn-svc");
    let calls = [call(Scope::Space, &svc, "churn-call")];
    let scr = script(Scope::Space, "churn-script");
    let changes = || vec![versions::service(&svc, &calls), versions::script(&scr)];
    versions::put(&h.stores, h.admin_id, changes()).await?;
    let fresh_svc = approved_content(&h.db, ObjectKind::Service, "churn-svc").await?;
    let fresh_script = approved_content(&h.db, ObjectKind::Script, "churn-script").await?;
    let mut svc_content = fresh_svc.clone();
    svc_content["api_calls"]["churn-call"]["tags"] = json!([]);
    let mut script_content = fresh_script.clone();
    script_content["tags"] = json!([]);
    age(&h.db, ObjectKind::Service, "churn-svc", &svc_content).await?;
    age(&h.db, ObjectKind::Script, "churn-script", &script_content).await?;

    // A re-save of the same definitions (what the API, `make seed` and the control plane do).
    versions::propose(&h.stores, h.admin_id, changes()).await?;
    assert!(versioning::change_sets(&h.stores).await?.is_empty());

    // A re-import of the same pack into the space.
    let mut svc_only = fresh_svc.clone();
    let api_calls = svc_only
        .as_object_mut()
        .and_then(|o| o.remove("api_calls"))
        .context("api_calls")?;
    let pack: switchyard::pack::Pack = serde_json::from_value(json!({
        "version": switchyard::pack::PACK_VERSION,
        "services": {"churn-svc": svc_only},
        "api_calls": api_calls,
        "scripts": {"churn-script": fresh_script},
    }))?;
    let report =
        switchyard::pack::import(&h.stores, &pack, false, Scope::Space, Some(h.admin_id)).await?;
    assert!(report.is_idempotent_no_op(), "{report:?}");
    assert!(versioning::change_sets(&h.stores).await?.is_empty());
    h.db.teardown().await
}

/// Re-hashes every approved version from its stored content and its dependencies' hashes, as a
/// space approved before issue #53 had them: aging one object's content changes the hash of
/// everything pinned to it.
async fn rehash_approved(db: &ScratchDb) -> Result<()> {
    let rows = db
        .conn
        .query_all(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT kind, slug, content, hash FROM versions WHERE status = 'approved'",
        ))
        .await?;
    let mut heads: BTreeMap<(String, String), (Value, String)> = BTreeMap::new();
    for r in rows {
        let key = (r.try_get("", "kind")?, r.try_get("", "slug")?);
        heads.insert(key, (r.try_get("", "content")?, r.try_get("", "hash")?));
    }
    // Dependencies are shallow: a fixed point within as many rounds as there are versions.
    for _ in 0..=heads.len() {
        let mut changed = false;
        for (kind, slug) in heads.keys().cloned().collect::<Vec<_>>() {
            let k: ObjectKind = kind.parse().map_err(anyhow::Error::msg)?;
            let content = heads[&(kind.clone(), slug.clone())].0.clone();
            let deps: BTreeMap<String, String> = versioning::content::refs_of(k, &content)
                .into_iter()
                .filter_map(|(dk, ds)| {
                    let h = heads.get(&(dk.as_str().to_owned(), ds.as_str().to_owned()))?;
                    Some((format!("{dk}:{ds}"), h.1.clone()))
                })
                .collect();
            let hash = version_hash(k, &slug, false, &content, &deps);
            let entry = heads.get_mut(&(kind, slug)).context("head")?;
            if entry.1 != hash {
                entry.1 = hash;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    for ((kind, slug), (_, hash)) in heads {
        db.conn
            .execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE versions SET hash = $1 WHERE kind = $2 AND slug = $3 AND status = 'approved'",
                [hash.into(), kind.into(), slug.into()],
            ))
            .await?;
    }
    Ok(())
}

/// A plugin re-applied over versions approved before issue #53 (their content still holding
/// `tags`) finds every object unchanged and proposes nothing.
#[tokio::test]
async fn a_plugin_reapply_over_an_aged_version_proposes_nothing() -> Result<()> {
    use crate::plugin_support::{TOKEN, V1, apply, pending};
    use switchyard::plugin::Change;

    let w = crate::nested_support::world(&[]).await?;
    apply(&w, V1, Some(TOKEN), false).await?;
    versions::approve_all(&w.stores, w.admin_id).await?;
    let mut svc = approved_content(&w.db, ObjectKind::Service, "example").await?;
    svc["api_calls"]["example-get-item"]["tags"] = json!(["legacy"]);
    age(&w.db, ObjectKind::Service, "example", &svc).await?;
    let mut script = approved_content(&w.db, ObjectKind::Script, "example-normalize").await?;
    script["tags"] = json!(["legacy"]);
    age(&w.db, ObjectKind::Script, "example-normalize", &script).await?;
    rehash_approved(&w.db).await?;

    let report = apply(&w, V1, None, false).await?;
    for o in &report.objects {
        assert_eq!(o.change, Change::Unchanged, "{} {}", o.kind, o.slug);
    }
    assert!(pending(&w).await?.is_empty(), "nothing is proposed");
    w.db.teardown().await
}
