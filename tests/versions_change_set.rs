//! Roadmap 2c "Hotovo": drafts never touch production, the cascade pins dependents, and a change
//! set switches atomically — or not at all.

mod common;

use anyhow::{Result, anyhow};
use common::ScratchDb;
use common::versions::{self as v, approve_all};
use std::collections::{BTreeMap, BTreeSet};
use switchyard::authz::Approver;
use switchyard::model::{
    Access, ApiCall, Budgets, EndpointDef, EndpointItem, ObjectKind, Origin, Pagination, Scope,
    ScriptDef, Service, Slug, VersionStatus,
};
use switchyard::store::Stores;
use switchyard::versioning::{self, ChangeKind, DecideError, DraftChange, DraftError};
use uuid::Uuid;

fn slug(s: &str) -> Slug {
    s.parse().unwrap()
}

fn svc(name: &str) -> Service {
    let base_url: url::Url = format!("https://{name}.example.com/").parse().unwrap();
    Service {
        scope: Scope::Space,
        slug: slug(name),
        origin_allowlist: BTreeSet::from([Origin::of(&base_url).unwrap()]),
        base_url,
        default_headers: BTreeMap::new(),
        timeout_ms: 5_000,
        max_concurrency: 4,
        rate_limit_per_min: None,
        max_response_bytes: 1_000_000,
    }
}

fn call(service: &str, name: &str) -> ApiCall {
    ApiCall {
        scope: Scope::Space,
        slug: slug(name),
        service_slug: slug(service),
        method: http::Method::GET,
        path_template: "/things".to_owned(),
        query_fixed: BTreeMap::new(),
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

fn script(name: &str, instance: &Slug) -> ScriptDef {
    ScriptDef {
        scope: Scope::Space,
        slug: slug(name),
        source: "pub async fn main(args) { 1 }".to_owned(),
        params: vec![],
        instances: BTreeSet::from([instance.clone()]),
        budgets: Budgets::default(),
        description: None,
        endpoints: Default::default(),
        commands: Default::default(),
        agents: Default::default(),
    }
}

fn endpoint(name: &str, items: Vec<EndpointItem>) -> EndpointDef {
    EndpointDef {
        scope: Scope::Space,
        slug: slug(name),
        items,
        write_ceiling: Access::Read,
        budgets: Budgets::default(),
        instructions: None,
        enabled: true,
        aliases: BTreeMap::new(),
    }
}

/// crm + its instance + a script over it + an endpoint listing both, proposed by `editor`.
async fn propose_world(stores: &Stores, editor: Uuid) -> Result<()> {
    let s = svc("crm");
    let inst = v::instance_over(&s)?;
    v::propose(
        stores,
        editor,
        vec![
            v::service(&s, &[(call("crm", "list-things"), BTreeSet::new())]),
            v::instance(&inst),
            v::script(&script("report", &inst.slug)),
            v::endpoint(&endpoint(
                "ep",
                vec![
                    EndpointItem::Instance(inst.slug.clone()),
                    EndpointItem::Script(slug("report")),
                ],
            )),
        ],
    )
    .await
}

async fn generation(stores: &Stores) -> Result<u64> {
    Ok(stores.meta().definitions_generation().await?)
}

#[tokio::test]
async fn a_change_set_switches_atomically() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let editor = db.create_user_with(&["member", "editor"]).await?;
    let approver = db.create_user_with(&["member", "approver"]).await?;

    propose_world(&stores, editor).await?;
    assert!(
        stores.service().list(Scope::Space).await?.is_empty(),
        "a draft never reaches the live tables"
    );
    let sets = versioning::change_sets(&stores).await?;
    assert_eq!(sets.len(), 1, "connected by references");
    assert_eq!(sets[0].entries.len(), 4);
    assert!(
        sets[0]
            .entries
            .iter()
            .all(|e| e.change == ChangeKind::Created)
    );

    let before = generation(&stores).await?;
    approve_all(&stores, approver).await?;
    assert_eq!(
        generation(&stores).await?,
        before + 1,
        "one bump per approval"
    );
    assert!(versioning::change_sets(&stores).await?.is_empty());
    let ep = switchyard::resolve::build_plan(&stores, Scope::Space, &slug("ep")).await?;
    assert!(ep.tool("list-things").is_some() && ep.tool("report").is_some());

    // A new method cascades: the instance, the script and the endpoint get re-pinned versions.
    let s = svc("crm");
    let calls = [
        (call("crm", "list-things"), BTreeSet::new()),
        (call("crm", "get-thing"), BTreeSet::new()),
    ];
    v::propose(&stores, editor, vec![v::service(&s, &calls)]).await?;
    let sets = versioning::change_sets(&stores).await?;
    assert_eq!(sets.len(), 1);
    let kinds: BTreeMap<ObjectKind, ChangeKind> = sets[0]
        .entries
        .iter()
        .map(|e| (e.pending.kind, e.change))
        .collect();
    assert_eq!(kinds[&ObjectKind::Service], ChangeKind::Modified);
    assert_eq!(kinds[&ObjectKind::Instance], ChangeKind::Repinned);
    assert_eq!(kinds[&ObjectKind::Script], ChangeKind::Repinned);
    assert_eq!(kinds[&ObjectKind::Endpoint], ChangeKind::Repinned);
    let service_version = sets[0].entries[0].pending.id;

    // Production keeps running the approved state.
    let plan = switchyard::resolve::build_plan(&stores, Scope::Space, &slug("ep")).await?;
    assert!(plan.tool("get-thing").is_none());

    // A second edit keeps the pending version's id and changes its hash.
    let calls = [
        (call("crm", "list-things"), BTreeSet::new()),
        (call("crm", "get-thing-v2"), BTreeSet::new()),
    ];
    v::propose(&stores, editor, vec![v::service(&s, &calls)]).await?;
    let again = versioning::load_set(&stores, service_version)
        .await?
        .ok_or_else(|| anyhow!("set gone"))?;
    assert_ne!(again.hash, sets[0].hash);
    assert!(
        again
            .entries
            .iter()
            .any(|e| e.pending.id == service_version)
    );

    // A stale hash changes nothing.
    let who = Approver::for_tests(approver);
    let gen_before = generation(&stores).await?;
    let err = versioning::approve(&stores, &who, service_version, &sets[0].hash, false)
        .await
        .unwrap_err();
    assert!(matches!(err, DecideError::Stale), "{err}");
    assert_eq!(generation(&stores).await?, gen_before);

    versioning::approve(&stores, &who, service_version, &again.hash, false)
        .await
        .map_err(|e| anyhow!("{e}"))?;
    let plan = switchyard::resolve::build_plan(&stores, Scope::Space, &slug("ep")).await?;
    assert!(plan.tool("get-thing-v2").is_some() && plan.tool("get-thing").is_none());
    let history = stores
        .version()
        .history(ObjectKind::Service, &slug("crm"))
        .await?;
    assert_eq!(
        history.len(),
        2,
        "the second edit reused the pending version"
    );
    assert_eq!(history[0].status, VersionStatus::Approved);
    assert!(
        history[1..]
            .iter()
            .all(|h| h.status == VersionStatus::Superseded)
    );
    db.teardown().await
}

#[tokio::test]
async fn reject_discard_and_four_eyes() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let editor = db.create_user_with(&["member", "editor"]).await?;
    let approver = db.create_user_with(&["member", "approver"]).await?;
    propose_world(&stores, editor).await?;
    let set = versioning::change_sets(&stores).await?.remove(0);
    let any = set.entries[0].pending.id;

    // Four eyes: the author cannot approve; someone else can.
    let err = versioning::approve(&stores, &Approver::for_tests(editor), any, &set.hash, true)
        .await
        .unwrap_err();
    assert!(matches!(err, DecideError::FourEyes), "{err}");

    // Another editor re-saving the same content does not take authorship of it: no new version,
    // and the pending one keeps its id, author and `updated_at`.
    let other = db.create_user_with(&["member", "editor"]).await?;
    let versions_before = stores.version().current().await?.len();
    propose_world(&stores, other).await?;
    let resaved = versioning::change_sets(&stores).await?.remove(0);
    assert_eq!(resaved.hash, set.hash);
    assert_eq!(stores.version().current().await?.len(), versions_before);
    assert_eq!(resaved.entries.len(), set.entries.len());
    for (after, before) in resaved.entries.iter().zip(&set.entries) {
        assert_eq!(after.pending.id, before.pending.id);
        assert_eq!(after.pending.author, Some(editor));
        assert_eq!(after.pending.updated_at, before.pending.updated_at);
    }
    let err = versioning::approve(&stores, &Approver::for_tests(editor), any, &set.hash, true)
        .await
        .unwrap_err();
    assert!(matches!(err, DecideError::FourEyes), "{err}");

    versioning::reject(&stores, &Approver::for_tests(approver), any, &set.hash)
        .await
        .map_err(|e| anyhow!("{e}"))?;
    assert!(versioning::change_sets(&stores).await?.is_empty());
    assert!(stores.service().list(Scope::Space).await?.is_empty());
    let history = stores
        .version()
        .history(ObjectKind::Service, &slug("crm"))
        .await?;
    assert_eq!(history[0].status, VersionStatus::Rejected);

    propose_world(&stores, editor).await?;
    let set = versioning::change_sets(&stores).await?.remove(0);
    versioning::discard(&stores, editor, set.entries[0].pending.id, &set.hash)
        .await
        .map_err(|e| anyhow!("{e}"))?;
    assert!(versioning::change_sets(&stores).await?.is_empty());

    propose_world(&stores, editor).await?;
    let set = versioning::change_sets(&stores).await?.remove(0);
    versioning::approve(
        &stores,
        &Approver::for_tests(approver),
        set.entries[0].pending.id,
        &set.hash,
        true,
    )
    .await
    .map_err(|e| anyhow!("{e}"))?;
    assert_eq!(stores.service().list(Scope::Space).await?.len(), 1);
    db.teardown().await
}

#[tokio::test]
async fn an_invalid_switch_rolls_back_entirely() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let editor = db.create_user_with(&["member", "editor"]).await?;
    let approver = db.create_user_with(&["member", "approver"]).await?;
    let mallory = db.create_user().await?;
    propose_world(&stores, editor).await?;
    approve_all(&stores, approver).await?;

    // Deleting an instance an approved endpoint still lists does not even make a draft.
    let err = versioning::propose(
        &stores,
        Some(editor),
        vec![DraftChange::Delete {
            kind: ObjectKind::Instance,
            slug: slug("crm-inst"),
        }],
    )
    .await
    .unwrap_err();
    assert!(matches!(err, DraftError::Invalid(_)), "{err}");

    // A new script and the endpoint listing it; then someone's personal script takes the slug.
    let inst = slug("crm-inst");
    v::propose(
        &stores,
        editor,
        vec![
            v::script(&script("late", &inst)),
            v::endpoint(&endpoint(
                "ep",
                vec![
                    EndpointItem::Instance(inst.clone()),
                    EndpointItem::Script(slug("report")),
                    EndpointItem::Script(slug("late")),
                ],
            )),
        ],
    )
    .await?;
    let mut personal = script("late", &inst);
    personal.scope = Scope::User(mallory);
    personal.instances.clear();
    let err = stores
        .script()
        .create(&personal, &BTreeSet::new())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("already taken"), "{err}");
    // Only a row slipped in past the stores (no create path allows it) makes approval fail.
    use sea_orm::ConnectionTrait;
    db.conn
        .execute_unprepared(&format!(
            "INSERT INTO scripts (scope_kind, owner_id, slug, source) \
             VALUES ('user', '{mallory}', 'late', '()')"
        ))
        .await?;

    let set = versioning::change_sets(&stores).await?.remove(0);
    let gen_before = generation(&stores).await?;
    let err = versioning::approve(
        &stores,
        &Approver::for_tests(approver),
        set.entries[0].pending.id,
        &set.hash,
        false,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, DecideError::Invalid(_)), "{err}");
    assert_eq!(generation(&stores).await?, gen_before);
    let ep = stores
        .endpoint()
        .get(Scope::Space, &slug("ep"))
        .await?
        .unwrap();
    assert_eq!(ep.items.len(), 2, "the endpoint was not switched either");
    assert_eq!(
        versioning::change_sets(&stores).await?.len(),
        1,
        "still pending"
    );
    db.teardown().await
}

#[tokio::test]
async fn a_space_row_is_written_only_by_an_approval() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let err = stores.service().create(&svc("direct")).await.unwrap_err();
    assert!(err.to_string().contains("approving a change set"), "{err}");
    let sql = "INSERT INTO services (scope_kind, slug, base_url, origin_allowlist, timeout_ms, \
               max_concurrency, rate_limit_per_min, max_response_bytes) VALUES ('space', 'raw', \
               'https://raw.example.com/', '[]', 1, 1, 0, 1)";
    use sea_orm::ConnectionTrait;
    assert!(
        db.conn.execute_unprepared(sql).await.is_err(),
        "the CHECK holds"
    );
    db.teardown().await
}
