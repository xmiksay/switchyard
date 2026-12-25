//! Fáze 5 "Hotovo": installing a plugin makes only drafts (with their provenance), a secret never
//! lands in plain text, collisions are refused whole, a re-apply is a no-op, and the `base_url`
//! parameter moves the service and its instance (never an authorized one, I5).

mod common;
mod fixture;
mod nested_support;
mod plugin_support;

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;

use switchyard::model::{ApiCall, ObjectKind, Scope, Service};
use switchyard::plugin::{Change, PluginError};
use switchyard::store::HookWrite;
use switchyard::versioning::content::Content;

use common::versions;
use nested_support::world;
use plugin_support::{
    TOKEN, V1, apply, apply_with, change_of, db_text, input, live_plugin, pending, pending_of,
    plugin_id, slug,
};

#[tokio::test]
async fn everything_arrives_as_a_draft_with_its_provenance() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    let report = apply(&w, V1, None, false).await?;
    assert!(report.missing.contains("token"), "{report:?}");
    assert_eq!(
        change_of(&report, "service", "example"),
        Some(Change::Created)
    );
    let id = plugin_id(&w).await?;
    assert_eq!(live_plugin(&w, "services", "example").await?, None);
    assert_eq!(live_plugin(&w, "instances", "example").await?, None);
    let ours: Vec<_> = pending(&w)
        .await?
        .into_iter()
        .filter(|v| v.slug.as_str().starts_with("example"))
        .collect();
    let kinds: BTreeSet<(ObjectKind, String)> = ours
        .iter()
        .map(|v| (v.kind, v.slug.as_str().to_owned()))
        .collect();
    assert_eq!(
        kinds,
        BTreeSet::from([
            (ObjectKind::Service, "example".to_owned()),
            (ObjectKind::Instance, "example".to_owned()),
            (ObjectKind::Script, "example-normalize".to_owned()),
            (ObjectKind::Script, "example-old".to_owned()),
            (ObjectKind::Endpoint, "example".to_owned()),
        ])
    );
    assert!(ours.iter().all(|v| v.plugin == Some(id)), "{ours:?}");

    let hook = w
        .stores
        .hook()
        .get(&slug("example-events"))
        .await?
        .expect("hook");
    assert!(!hook.enabled && hook.target.is_none() && !hook.has_secret);
    assert_eq!(
        w.stores
            .plugin()
            .hook_owner(&slug("example-events"))
            .await?,
        Some(Some(id))
    );

    versions::approve_all(&w.stores, w.admin_id).await?;
    for (table, s) in [
        ("services", "example"),
        ("api_calls", "example-get-item"),
        ("instances", "example"),
        ("scripts", "example-normalize"),
        ("endpoints", "example"),
    ] {
        assert_eq!(live_plugin(&w, table, s).await?, Some(Some(id)), "{table}");
    }
    // Without a token the instance is `none`.
    let inst = w
        .stores
        .instance()
        .get(Scope::Space, &slug("example"))
        .await?
        .expect("inst");
    assert_eq!(inst.authorization, None);
    Ok(())
}

#[tokio::test]
async fn a_token_never_lands_in_plain_text() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    let report = apply(&w, V1, Some(TOKEN), false).await?;
    assert!(report.missing.is_empty(), "{report:?}");
    let auth = pending_of(&w, ObjectKind::Authorization, "example-token")
        .await?
        .expect("a drafted authorization");
    assert!(auth.has_sealed);
    let inst = pending_of(&w, ObjectKind::Instance, "example")
        .await?
        .expect("inst");
    assert_eq!(inst.content["authorization"], "example-token");
    assert!(!db_text(&w).await?.contains(TOKEN));

    versions::approve_all(&w.stores, w.admin_id).await?;
    let live = w
        .stores
        .authorization()
        .get(Scope::Space, &slug("example-token"))
        .await?
        .expect("approved");
    assert!(live.credential.is_some());
    // An approved authorization's credential changes at once (T7), sealed too.
    let second = "a-second-plugin-token-value";
    let report = apply(&w, V1, Some(second), false).await?;
    assert!(report.is_no_op(), "{report:?}");
    let text = db_text(&w).await?;
    assert!(!text.contains(TOKEN) && !text.contains(second));
    Ok(())
}

#[tokio::test]
async fn collisions_are_refused_whole_and_nothing_is_written() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    // A space service of the user's, a personal api_call and a hook nobody's plugin made.
    let mut svc = nested_support::service(&w.fixture)?;
    svc.slug = slug("example");
    versions::put(&w.stores, w.admin_id, vec![versions::service(&svc, &[])]).await?;
    let mine = Service {
        scope: Scope::User(w.admin_id),
        slug: slug("mine"),
        ..svc.clone()
    };
    w.stores.service().create(&mine).await?;
    let call = ApiCall {
        scope: Scope::User(w.admin_id),
        slug: slug("example-get-item"),
        service_slug: slug("mine"),
        ..nested_support::call(
            "x",
            http::Method::GET,
            "/x",
            switchyard::model::Access::Read,
        )
    };
    w.stores.api_call().create(&call, &BTreeSet::new()).await?;
    w.stores
        .hook()
        .create(
            &slug("example-events"),
            Scope::Space,
            &HookWrite {
                description: None,
                script: None,
                verify: serde_json::from_value(serde_json::json!({
                    "preset": "token", "header": "x-token"
                }))?,
                limits: Default::default(),
                enabled: false,
            },
            None,
        )
        .await?;
    let before = pending(&w).await?.len();
    for dry_run in [true, false] {
        let Err(PluginError::Conflicts(found)) = apply(&w, V1, None, dry_run).await else {
            panic!("a conflict expected");
        };
        let found: BTreeSet<(&str, &str, &str)> = found
            .iter()
            .map(|c| (c.kind, c.slug.as_str(), c.owner.as_str()))
            .collect();
        assert_eq!(
            found,
            BTreeSet::from([
                ("api_call", "example-get-item", "personal"),
                ("hook", "example-events", "space"),
                ("service", "example", "space"),
            ])
        );
    }
    assert!(w.stores.plugin().get(&slug("example")).await?.is_none());
    assert_eq!(pending(&w).await?.len(), before);
    Ok(())
}

#[tokio::test]
async fn a_reapply_of_the_same_version_is_a_no_op() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    apply(&w, V1, None, false).await?;
    let drafts = pending(&w).await?;
    let again = apply(&w, V1, None, false).await?;
    assert!(again.is_no_op(), "{again:?}");
    assert_eq!(pending(&w).await?, drafts);
    versions::approve_all(&w.stores, w.admin_id).await?;
    assert!(apply(&w, V1, None, false).await?.is_no_op());
    assert!(pending(&w).await?.is_empty());
    // A dry run writes nothing, not even the plugin row of a fresh install.
    let Some(w2) = world(&[]).await? else {
        return Ok(());
    };
    let report = apply(&w2, V1, None, true).await?;
    assert!(report.dry_run && change_of(&report, "endpoint", "example") == Some(Change::Created));
    assert!(w2.stores.plugin().get(&slug("example")).await?.is_none());
    assert!(pending(&w2).await?.is_empty());
    assert!(
        w2.stores
            .hook()
            .get(&slug("example-events"))
            .await?
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn a_base_url_moves_the_service_but_never_an_authorized_instance() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    let mut self_hosted = input(&w, None);
    self_hosted
        .params
        .insert("base_url".into(), "https://git.example.org".into());
    apply_with(&w, V1, self_hosted.clone(), false).await?;
    let svc = pending_of(&w, ObjectKind::Service, "example")
        .await?
        .expect("svc");
    let Content::Service(c) = Content::parse(ObjectKind::Service, &svc.content)? else {
        panic!("a service");
    };
    assert_eq!(c.service.base_url, "https://git.example.org");
    assert_eq!(
        c.service.origin_allowlist,
        BTreeSet::from(["https://git.example.org".to_owned()])
    );
    let inst = pending_of(&w, ObjectKind::Instance, "example")
        .await?
        .expect("inst");
    assert_eq!(inst.content["bound_origin"], "https://git.example.org");

    // With a token bound (and approved), the origin may not move any more.
    apply(&w, V1, Some(TOKEN), false).await?;
    versions::approve_all(&w.stores, w.admin_id).await?;
    let mut elsewhere = input(&w, None);
    elsewhere.params = BTreeMap::from([("base_url".into(), "https://other.example.org".into())]);
    let Err(PluginError::Invalid(errors)) = apply_with(&w, V1, elsewhere, false).await else {
        panic!("I5 must refuse");
    };
    assert!(
        errors.iter().any(|e| e.contains("authorization")),
        "{errors:?}"
    );
    Ok(())
}
