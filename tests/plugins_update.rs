//! Fáze 5 "Hotovo": an update (v1 → v2) drafts only what changed and tombstones what is gone; an
//! instance keeps its authorization, a hook its secret, target and `enabled`. An editor's change
//! keeps the provenance, and the next apply overwrites it (Rozhodnutí 5/O4).

mod common;
mod fixture;
mod nested_support;
mod plugin_support;

use std::collections::BTreeSet;

use anyhow::Result;

use switchyard::model::{ObjectKind, Scope};
use switchyard::plugin::Change;
use switchyard::secret::Secret;
use switchyard::store::HookWrite;
use switchyard::versioning::DraftChange;
use switchyard::versioning::content::Content;

use common::versions;
use nested_support::world;
use plugin_support::{TOKEN, V1, V2, apply, change_of, pending, pending_of, plugin_id, slug};

#[tokio::test]
async fn an_update_drafts_only_what_changed() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    apply(&w, V1, Some(TOKEN), false).await?;
    versions::approve_all(&w.stores, w.admin_id).await?;
    // The admin wires the hook: secret, a handler script, enabled.
    let handler = nested_support::endpoint_script(Scope::Space, "handler", "b");
    versions::put(&w.stores, w.admin_id, vec![versions::script(&handler)]).await?;
    let hook = w
        .stores
        .hook()
        .get(&slug("example-events"))
        .await?
        .expect("hook");
    w.stores
        .hook()
        .set_secret(hook.id, &Secret::for_tests("hook-secret"))
        .await?;
    w.stores
        .hook()
        .update(
            hook.id,
            &HookWrite {
                description: hook.description.clone(),
                script: Some(slug("handler")),
                verify: hook.verify.clone(),
                limits: hook.limits,
                enabled: true,
            },
        )
        .await?;

    let report = apply(&w, V2, None, false).await?;
    for (kind, s, change) in [
        ("service", "example", Change::Unchanged),
        ("api_call", "example-get-item", Change::Unchanged),
        ("instance", "example", Change::Unchanged),
        ("authorization", "example-token", Change::Unchanged),
        ("script", "example-normalize", Change::Updated),
        ("script", "example-old", Change::Deleted),
        ("endpoint", "example", Change::Unchanged),
        ("hook", "example-events", Change::Updated),
    ] {
        assert_eq!(change_of(&report, kind, s), Some(change), "{kind} {s}");
    }
    assert!(report.missing.is_empty(), "the token stays: {report:?}");
    let drafted: BTreeSet<(ObjectKind, String, bool)> = pending(&w)
        .await?
        .into_iter()
        .map(|v| (v.kind, v.slug.as_str().to_owned(), v.deleted))
        .collect();
    assert_eq!(
        drafted,
        BTreeSet::from([
            (ObjectKind::Script, "example-normalize".to_owned(), false),
            (ObjectKind::Script, "example-old".to_owned(), true),
            // Only re-pinned (the cascade): its content is unchanged.
            (ObjectKind::Endpoint, "example".to_owned(), false),
        ])
    );
    let inst = w
        .stores
        .instance()
        .get(Scope::Space, &slug("example"))
        .await?
        .expect("inst");
    assert_eq!(inst.authorization, Some(slug("example-token")));
    let hook = w
        .stores
        .hook()
        .get(&slug("example-events"))
        .await?
        .expect("hook");
    assert_eq!(hook.verify.headers, vec!["user-agent".to_owned()]);
    assert!(hook.has_secret && hook.enabled);
    assert_eq!(hook.target.map(|t| t.script), Some(slug("handler")));
    let row = w.stores.plugin().get(&slug("example")).await?.expect("row");
    assert_eq!(row.version, "1.1.0");

    versions::approve_all(&w.stores, w.admin_id).await?;
    assert!(
        w.stores
            .script()
            .get(Scope::Space, &slug("example-old"))
            .await?
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn an_editors_change_keeps_the_provenance_until_the_next_apply() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    apply(&w, V1, None, false).await?;
    versions::approve_all(&w.stores, w.admin_id).await?;
    let id = plugin_id(&w).await?;
    let editor = w.db.create_user_with(&["member", "editor"]).await?;
    let approved = pending_of(&w, ObjectKind::Script, "example-normalize").await?;
    assert!(approved.is_none());
    let mut script =
        switchyard::versioning::object(&w.stores, ObjectKind::Script, &slug("example-normalize"))
            .await?
            .approved
            .expect("approved");
    let Content::Script(mut c) = Content::parse(ObjectKind::Script, &script.content)? else {
        panic!("a script");
    };
    c.source = "\"edited\"".to_owned();
    versions::propose(
        &w.stores,
        editor,
        vec![DraftChange::upsert(
            slug("example-normalize"),
            Content::Script(c),
        )],
    )
    .await?;
    let edited = pending_of(&w, ObjectKind::Script, "example-normalize")
        .await?
        .expect("a draft");
    assert_eq!(edited.plugin, Some(id), "an edit inherits the provenance");
    assert_eq!(edited.author, Some(editor));

    // O4: the plugin owns its objects — the next apply puts the manifest's content back.
    let report = apply(&w, V1, None, false).await?;
    assert_eq!(
        change_of(&report, "script", "example-normalize"),
        Some(Change::Updated)
    );
    script = pending_of(&w, ObjectKind::Script, "example-normalize")
        .await?
        .expect("still a draft");
    assert!(
        script.content["source"]
            .as_str()
            .unwrap_or_default()
            .contains("json_parse")
    );
    assert_eq!(script.plugin, Some(id));
    Ok(())
}
