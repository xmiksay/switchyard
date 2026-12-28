//! `run.rs`'s unit tests, split out to keep that file under the workspace's 400-line cap — same
//! `#[path = "..._tests.rs"]` split as `cli::call`/`http::bind`. Everything requiring a real
//! Postgres (batching, the actual `DELETE`, session purge) lives in `tests/retention.rs`
//! instead: `cutoff_for` is the one piece of this file's logic that's pure.

use super::*;

#[test]
fn zero_retention_days_means_keep_forever() {
    assert!(cutoff_for(0).is_none());
}

#[test]
fn nonzero_retention_days_cuts_off_that_many_days_ago() {
    let before = Utc::now() - Duration::days(30);
    let cutoff = cutoff_for(30).expect("nonzero retention has a cutoff");
    let after = Utc::now() - Duration::days(30);
    // `Utc::now()` moves between the two bracketing calls above, so assert a window rather
    // than an exact instant.
    assert!(cutoff >= before && cutoff <= after);
}

#[test]
fn review_visibility_reaches_the_lineage_with_one_bound_value_per_slug() {
    use sea_orm::QueryTrait;
    let vis = RunVisibility::For {
        user_id: uuid::Uuid::nil(),
        review_slugs: vec!["a".to_owned(), "b".to_owned()],
        endpoints: None,
        trigger_reviews: Vec::new(),
        agent_reads: Vec::new(),
        agent_writes: Vec::new(),
    };
    let sql = runs::Entity::find()
        .filter(visibility_cond(&vis))
        .build(DatabaseBackend::Postgres)
        .to_string();
    assert!(
        sql.contains(r#"jsonb_exists("runs"."review_lineage", 'a') OR jsonb_exists("runs"."review_lineage", 'b')"#),
        "{sql}"
    );
}

#[test]
fn an_endpoint_restriction_narrows_every_run_the_user_sees() {
    use sea_orm::QueryTrait;
    let vis = RunVisibility::For {
        user_id: uuid::Uuid::nil(),
        review_slugs: Vec::new(),
        endpoints: Some(vec!["a".to_owned()]),
        trigger_reviews: Vec::new(),
        agent_reads: Vec::new(),
        agent_writes: Vec::new(),
    };
    let sql = runs::Entity::find()
        .filter(visibility_cond(&vis))
        .build(DatabaseBackend::Postgres)
        .to_string();
    assert!(
        sql.contains(
            r#"AND ("runs"."endpoint_slug" IN ('a') OR jsonb_exists("runs"."review_lineage", 'a'))"#
        ),
        "{sql}"
    );
}

#[test]
fn a_trigger_review_reaches_only_runs_no_person_started() {
    use sea_orm::QueryTrait;
    let vis = RunVisibility::For {
        user_id: uuid::Uuid::nil(),
        review_slugs: Vec::new(),
        endpoints: None,
        trigger_reviews: vec![("hook".to_owned(), "gh".to_owned())],
        agent_reads: Vec::new(),
        agent_writes: Vec::new(),
    };
    let sql = runs::Entity::find()
        .filter(visibility_cond(&vis))
        .build(DatabaseBackend::Postgres)
        .to_string();
    assert!(
        sql.contains(
            r#"("runs"."owner_id" IS NULL AND "runs"."initiator_user_id" IS NULL AND "runs"."caller_kind" = 'hook' AND "runs"."caller_id" = 'gh')"#
        ),
        "{sql}"
    );
}

fn for_user(user_id: uuid::Uuid, agent_reads: &[&str]) -> RunVisibility {
    RunVisibility::For {
        user_id,
        review_slugs: Vec::new(),
        endpoints: None,
        trigger_reviews: Vec::new(),
        agent_reads: agent_reads.iter().map(|s| (*s).to_owned()).collect(),
        agent_writes: Vec::new(),
    }
}

#[test]
fn an_agent_read_claim_never_reaches_a_personal_agent() {
    use sea_orm::QueryTrait;
    let sql = runs::Entity::find()
        .filter(visibility_cond(&for_user(uuid::Uuid::nil(), &["rev"])))
        .build(DatabaseBackend::Postgres)
        .to_string();
    assert!(
        sql.contains("(runs.agent_slug = ANY(ARRAY ['rev']) AND runs.agent_owner_id IS NULL)"),
        "{sql}"
    );
    assert!(
        sql.contains("(runs.agent_owner_id = '00000000-0000-0000-0000-000000000000')"),
        "{sql}"
    );
}

/// An agent run and one child run under it, in `child_scope`.
async fn agent_tree(
    store: &RunStore,
    agent_scope: crate::model::Scope,
    initiator: uuid::Uuid,
    child_scope: crate::model::Scope,
) -> anyhow::Result<(uuid::Uuid, uuid::Uuid)> {
    let mut agent = NewRun::for_tests(agent_scope, Some(initiator), "cmds");
    agent.endpoint_slug = None;
    agent.target_kind = RunTargetKind::Agent;
    agent.agent_slug = Some("rev".to_owned());
    let agent_id = store.start(&agent).await?;
    let mut child = NewRun::for_tests(child_scope, Some(initiator), "cmds");
    child.parent_run_id = Some(agent_id);
    Ok((agent_id, store.start(&child).await?))
}

#[tokio::test]
async fn a_personal_agents_tree_is_its_owners_and_a_space_agents_its_readers() -> anyhow::Result<()>
{
    use crate::model::Scope;
    let Some(db) = crate::store::test_support::ScratchDb::create().await? else {
        return Ok(());
    };
    let (owner, reader) = (db.create_user().await?, db.create_user().await?);
    let store = RunStore::new(db.db.clone());
    let visible = |vis: RunVisibility, id: uuid::Uuid| {
        let store = store.clone();
        async move { store.get(&vis, id).await.map(|r| r.is_some()) }
    };

    // Each case asserts the SQL and its pure twin `authz::can_read_run` agree.
    let pure_run = |user: uuid::Uuid,
                    claims: &[&str],
                    agent_scope: &Scope,
                    run_scope: &Scope,
                    session: bool| {
        let claims: Vec<String> = claims.iter().map(|c| (*c).to_owned()).collect();
        let who = crate::authz::Principal::user(
            user,
            std::sync::Arc::new(crate::authz::Perms::parse(&claims)),
            crate::authz::EndpointGrants::All,
        );
        let slug: crate::model::Slug = "rev".parse().expect("a valid slug");
        crate::authz::can_read_run(
            &who,
            crate::authz::RunRef {
                scope: run_scope,
                initiator: Some(owner),
                initiator_token: None,
                endpoint_slug: Some(&"cmds".parse().expect("a valid slug")),
                ancestor_endpoints: &[],
                trigger: None,
                agent: Some((agent_scope, &slug)),
                session,
                test: false,
            },
        )
    };
    let pure = |user, claims: &[&str], agent_scope: &Scope, run_scope: &Scope| {
        pure_run(user, claims, agent_scope, run_scope, false)
    };

    // A personal agent calling a space endpoint: the child run is in the space.
    let mine = Scope::User(owner);
    let (agent, child) = agent_tree(&store, mine, owner, Scope::Space).await?;
    for (id, run_scope) in [(agent, &mine), (child, &Scope::Space)] {
        assert!(
            visible(for_user(owner, &[]), id).await?,
            "the owner reads it"
        );
        assert!(pure(owner, &["member"], &mine, run_scope));
        assert!(
            !visible(for_user(reader, &["rev"]), id).await?,
            "a claim never reaches a personal agent"
        );
        assert!(!pure(
            reader,
            &["member", "agent.rev.read"],
            &mine,
            run_scope
        ));
    }

    // A space agent: its readers read the tree; its initiator alone does not.
    let (agent, child) = agent_tree(&store, Scope::Space, owner, Scope::Space).await?;
    for id in [agent, child] {
        assert!(visible(for_user(reader, &["rev"]), id).await?);
        assert!(pure(
            reader,
            &["member", "agent.rev.read"],
            &Scope::Space,
            &Scope::Space
        ));
        assert!(!visible(for_user(owner, &[]), id).await?);
        assert!(!pure(owner, &["member"], &Scope::Space, &Scope::Space));
    }

    // A space agent's session (Fáze 8): its writers read the session's own run, not the child.
    let (agent, child) = agent_tree(&store, Scope::Space, owner, Scope::Space).await?;
    crate::store::AgentSessionStore::new(db.db.clone())
        .create(&crate::model::NewSession {
            id: agent,
            scope: Scope::Space,
            agent_slug: "rev".into(),
            definition_digest: "d".into(),
            draft: false,
            started_by: Some(owner),
            started_by_script: None,
            idle_timeout_ms: 1000,
            workspace_ttl_ms: 1000,
            prompt: "hi".into(),
            author: crate::model::MessageAuthor::user(Some(owner)),
        })
        .await?;
    let writer = |writes: &[&str]| RunVisibility::For {
        user_id: reader,
        review_slugs: Vec::new(),
        endpoints: None,
        trigger_reviews: Vec::new(),
        agent_reads: Vec::new(),
        agent_writes: writes.iter().map(|s| (*s).to_owned()).collect(),
    };
    let write_claim = ["member", "agent.rev.write"];
    assert!(visible(writer(&["rev"]), agent).await?);
    assert!(pure_run(
        reader,
        &write_claim,
        &Scope::Space,
        &Scope::Space,
        true
    ));
    assert!(!visible(writer(&["rev"]), child).await?);
    assert!(!pure_run(
        reader,
        &write_claim,
        &Scope::Space,
        &Scope::Space,
        false
    ));
    assert!(!visible(writer(&["other"]), agent).await?);
    db.teardown().await
}

/// Fáze 12: `agent.test` may answer `pending`, so a oneshot agent test run is its tester's to
/// read — never its children, nor a session's test run (a session is read by `read`/`write`).
#[tokio::test]
async fn a_oneshot_agent_test_run_is_its_testers() -> anyhow::Result<()> {
    use crate::model::Scope;
    let Some(db) = crate::store::test_support::ScratchDb::create().await? else {
        return Ok(());
    };
    let (tester, other) = (db.create_user().await?, db.create_user().await?);
    let store = RunStore::new(db.db.clone());
    let test_tree = || async {
        let mut root = NewRun::for_tests(Scope::Space, Some(tester), "cmds");
        root.endpoint_slug = None;
        root.target_kind = RunTargetKind::Agent;
        root.agent_slug = Some("rev".to_owned());
        root.channel = RunChannel::Test;
        let root_id = store.start(&root).await?;
        let mut child = NewRun::for_tests(Scope::Space, Some(tester), "cmds");
        child.parent_run_id = Some(root_id);
        child.channel = RunChannel::Nested;
        anyhow::Ok((root_id, store.start(&child).await?))
    };
    let visible = |user, id| {
        let store = store.clone();
        async move {
            store
                .get(&for_user(user, &[]), id)
                .await
                .map(|r| r.is_some())
        }
    };
    let (root, child) = test_tree().await?;
    assert!(
        visible(tester, root).await?,
        "the tester reads the test run"
    );
    assert!(!visible(other, root).await?, "nobody else without a claim");
    assert!(
        !visible(tester, child).await?,
        "the agent's own calls stay `read`'s"
    );

    // A session agent's test run: the session's, not the tester's.
    let (session_root, _) = test_tree().await?;
    crate::store::AgentSessionStore::new(db.db.clone())
        .create(&crate::model::NewSession {
            id: session_root,
            scope: Scope::Space,
            agent_slug: "rev".into(),
            definition_digest: "d".into(),
            draft: false,
            started_by: Some(tester),
            started_by_script: None,
            idle_timeout_ms: 1000,
            workspace_ttl_ms: 1000,
            prompt: "hi".into(),
            author: crate::model::MessageAuthor::user(Some(tester)),
        })
        .await?;
    assert!(!visible(tester, session_root).await?);
    db.teardown().await
}
