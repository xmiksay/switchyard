//! Agents and skills in a pack (roadmap Fáze 7): a space import proposes them as drafts and an
//! approval makes the agent startable; a personal import refuses them (their references only order
//! inside the space's change set). Skipped without `TEST_DATABASE_URL`.

mod agent_support;
mod command_support;
mod common;
mod fixture;
mod nested_support;
mod trigger_support;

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
    let Some(w) = agent_support::world().await? else {
        return Ok(());
    };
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
