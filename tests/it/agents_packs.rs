//! Agents and skills in a pack (roadmap Fáze 7): a space import proposes them as drafts and an
//! approval makes the agent startable; a personal import refuses them (their references only order
//! inside the space's change set).

use crate::agent_support;
use crate::common;

use anyhow::Result;
use switchyard::model::{Scope, Slug};
use switchyard::pack::{self, ImportChange, Pack};

fn pack_with_agent() -> Result<Pack> {
    let mut p: Pack = serde_norway::from_str("version: 2\n")?;
    p.skills.insert("guide".into(), agent_support::skill());
    let mut a = agent_support::reviewer();
    a.skills = ["guide".to_owned()].into();
    a.endpoints = Default::default();
    a.allowed_tools = vec!["Read".into()];
    p.agents.insert("packed".into(), a);
    Ok(p)
}

#[tokio::test]
async fn a_space_import_proposes_agents_and_skills() -> Result<()> {
    let w = agent_support::world().await?;
    let p = pack_with_agent()?;
    assert!(pack::validate(&p).is_ok(), "{:?}", pack::validate(&p));
    let report = pack::import(&w.stores, &p, false, Scope::Space, Some(w.admin_id)).await?;
    assert!(report.drafts);
    assert_eq!(
        report.agents,
        vec![("packed".to_owned(), ImportChange::Created)]
    );
    assert_eq!(
        report.skills,
        vec![("guide".to_owned(), ImportChange::Created)]
    );
    common::versions::approve_all(&w.stores, w.admin_id).await?;
    let slug: Slug = "packed".parse()?;
    assert!(w.stores.agent().get(Scope::Space, &slug).await?.is_some());

    let refused = pack::import(
        &w.stores,
        &p,
        true,
        Scope::User(w.admin_id),
        Some(w.admin_id),
    )
    .await;
    assert!(format!("{:?}", refused.expect_err("personal")).contains("space only"));
    w.db.teardown().await
}

/// Fáze 10: an agent's setup may use an instance the space already has (a plugin's `github-git`,
/// say) — the pack need not carry it; the plan checks it (here at approval: a missing one fails).
#[tokio::test]
async fn an_agent_setup_may_use_an_existing_space_instance() -> Result<()> {
    use axum::http::Method;
    use std::collections::BTreeSet;
    use switchyard::model::{Origin, Service};

    let w = agent_support::world().await?;
    let base_url: url::Url = "https://git.example".parse()?;
    let svc = Service {
        scope: Scope::Space,
        slug: "gitsvc".parse()?,
        base_url: base_url.clone(),
        origin_allowlist: BTreeSet::from([Origin::of(&base_url)?]),
        default_headers: Default::default(),
        timeout_ms: 5000,
        max_concurrency: 1,
        rate_limit_per_min: None,
        max_response_bytes: 1000,
    };
    common::versions::put(
        &w.stores,
        w.admin_id,
        vec![common::versions::service(&svc, &[])],
    )
    .await?;
    let cookie = w.admin_cookie.clone();
    for (path, body) in [
        (
            "/api/authorizations",
            serde_json::json!({"slug": "git-tok", "scope": "space", "kind": "token", "credential": "t-1"}),
        ),
        (
            "/api/instances",
            serde_json::json!({"slug": "git-inst", "scope": "space", "service": "gitsvc", "authorization": "git-tok"}),
        ),
    ] {
        let (status, b) = w
            .json(Method::POST, path, None, Some(&cookie), Some(body))
            .await;
        assert!(status.is_success(), "{status} {b:?}");
    }
    common::versions::approve_all(&w.stores, w.admin_id).await?;

    let with_setup = |auth: &str| -> Result<Pack> {
        let mut p = pack_with_agent()?;
        let a = p.agents.get_mut("packed").expect("agent");
        a.setup = serde_json::from_value(serde_json::json!([{"checkout": {
            "url": "https://git.example/r.git", "ref": "main", "path": "app", "auth": auth}}]))?;
        Ok(p)
    };
    let p = with_setup("git-inst")?;
    assert!(pack::validate(&p).is_ok(), "{:?}", pack::validate(&p));
    pack::import(&w.stores, &p, false, Scope::Space, Some(w.admin_id)).await?;
    common::versions::approve_all(&w.stores, w.admin_id).await?;
    let slug: Slug = "packed".parse()?;
    let agent = w.stores.agent().get(Scope::Space, &slug).await?;
    assert!(agent.is_some_and(|a| !a.spec.setup.is_empty()));

    // An instance that exists nowhere is still refused — by the store/plan, not the pack check.
    let mut ghost = with_setup("ghost")?;
    let moved = ghost.agents.remove("packed").expect("agent");
    ghost.agents.insert("ghosted".into(), moved);
    assert!(pack::validate(&ghost).is_ok());
    let imported = pack::import(&w.stores, &ghost, false, Scope::Space, Some(w.admin_id)).await;
    let approved = match imported {
        Err(e) => Err(anyhow::Error::from(e)),
        Ok(_) => common::versions::approve_all(&w.stores, w.admin_id).await,
    };
    assert!(
        approved.is_err(),
        "a missing setup instance must be refused"
    );
    w.db.teardown().await
}
