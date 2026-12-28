//! Migration round-trip: `up` creates every table the schema section of the skeleton
//! plan lists, and `down` actually reverses `up` — not just "doesn't error", but leaves
//! zero of those tables behind, so a second `up` recreates them from a clean slate.

use crate::common;

use std::collections::BTreeSet;

use anyhow::{Context, Result};
use common::ScratchDb;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use sea_orm_migration::MigratorTrait;
use switchyard::migration::Migrator;
use switchyard::model::{Access, ApiCall, Origin, Pagination, Scope, Service, Slug};
use switchyard::store::{StoreError, Stores};

/// Every table the plan's "Database schema" section lists, across all eight migrations.
const EXPECTED_TABLES: &[&str] = &[
    "users",
    "grants",
    "sessions",
    "service_tokens",
    "meta",
    "oauth_clients",
    "oauth_codes",
    "oauth_tokens",
    "oauth_consents",
    "oauth_consent_requests",
    "services",
    "plugins",
    "external_apps",
    "authorizations",
    "instances",
    "api_calls",
    "api_call_params",
    "scripts",
    "script_params",
    "script_instances",
    "script_endpoints",
    "tags",
    "api_call_tags",
    "script_tags",
    "endpoints",
    "endpoint_aliases",
    "endpoint_items",
    "runs",
    "run_calls",
    "service_token_endpoints",
    "state_entries",
    "commands",
    "command_params",
    "script_commands",
    "runners",
    "run_events",
    "scope_vars",
];

#[tokio::test]
async fn up_creates_every_expected_table() -> Result<()> {
    let db = ScratchDb::create().await?;

    // Exercises the same locked path the server takes at startup, not just
    // `Migrator::up` directly.
    db.migrate_up().await?;

    for table in EXPECTED_TABLES {
        assert!(
            table_exists(&db.conn, table).await?,
            "table {table:?} missing after `migrate up`"
        );
    }

    db.teardown().await
}

/// The migration lock goes and comes back on one session, so nothing in this database holds it
/// once `up` returned — on a pooled connection the unlock could reach another backend and an
/// idle connection would keep the lock.
#[tokio::test]
async fn the_migration_lock_is_released_after_up() -> Result<()> {
    let db = ScratchDb::create().await?;
    let session = switchyard::db::connect_session(&db.url).await?;
    switchyard::db::run_migrations_locked(&session).await?;
    let key = switchyard::db::MIGRATION_LOCK_KEY;
    let held = db
        .conn
        .query_one(Statement::from_string(
            DatabaseBackend::Postgres,
            format!(
                "SELECT count(*) AS n FROM pg_locks WHERE locktype = 'advisory' \
                 AND database = (SELECT oid FROM pg_database WHERE datname = current_database()) \
                 AND classid = {} AND objid = {}",
                key >> 32,
                key & 0xffff_ffff
            ),
        ))
        .await?
        .context("a count row")?
        .try_get::<i64>("", "n")?;
    assert_eq!(held, 0, "the migration lock outlived `up`");
    session.close().await?;
    db.teardown().await
}

#[tokio::test]
async fn up_down_up_round_trips() -> Result<()> {
    let db = ScratchDb::create().await?;

    Migrator::up(&db.conn, None).await.context("first `up`")?;
    for table in EXPECTED_TABLES {
        assert!(
            table_exists(&db.conn, table).await?,
            "table {table:?} missing after the first `up`"
        );
    }

    Migrator::down(&db.conn, None)
        .await
        .context("`down` (all migrations)")?;
    for table in EXPECTED_TABLES {
        assert!(
            !table_exists(&db.conn, table).await?,
            "table {table:?} survived a full `down` — down() does not reverse up()"
        );
    }

    Migrator::up(&db.conn, None).await.context("second `up`")?;
    for table in EXPECTED_TABLES {
        assert!(
            table_exists(&db.conn, table).await?,
            "table {table:?} missing after re-applying `up`"
        );
    }

    db.teardown().await
}

/// m0017 (Fáze 12) drops `env_from` from every `run` setup step that had one — the step parses
/// again (`deny_unknown_fields`) and keeps everything else.
#[tokio::test]
async fn m0017_strips_env_from_from_setup_steps() -> Result<()> {
    let db = ScratchDb::create().await?;
    // A scratch database is a copy of the migrated template: step back to before m0017.
    let after_m0016 = (Migrator::migrations().len() - 16) as u32;
    Migrator::down(&db.conn, Some(after_m0016))
        .await
        .context("down to m0016")?;
    let owner = db.create_user().await?;
    db.conn
        .execute_unprepared(&format!(
            "INSERT INTO agents (scope_kind, owner_id, slug, spec) VALUES ('user', '{owner}',              'old-agent', '{{\"model\": \"m\", \"setup\": [{{\"run\": {{\"script\": [\"x\"],              \"env_from\": {{\"T\": \"inst\"}}, \"max_duration_ms\": 1000}}}},              {{\"checkout\": {{\"url\": \"https://h/r\", \"ref\": \"main\", \"path\": \"a\"}}}}]}}')"
        ))
        .await?;
    Migrator::up(&db.conn, None).await.context("the rest")?;
    let row = db
        .conn
        .query_one(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT spec->'setup' AS s FROM agents WHERE slug = 'old-agent'".to_owned(),
        ))
        .await?
        .context("the agent")?;
    let setup: serde_json::Value = row.try_get("", "s")?;
    assert_eq!(
        setup,
        serde_json::json!([
            {"run": {"script": ["x"], "max_duration_ms": 1000}},
            {"checkout": {"url": "https://h/r", "ref": "main", "path": "a"}}
        ])
    );
    let steps: Vec<switchyard::model::SetupStep> = serde_json::from_value(setup)?;
    assert_eq!(steps.len(), 2);
    db.teardown().await
}

/// `api_calls.slug` is unique per kind across every scope (`ux_api_calls_slug`), not
/// per-service — a bare slug is what a script's `api(instance, method, ..)`, an endpoint
/// alias's method target and pack import/export all name, so two services defining the same
/// slug must be a constraint violation, not a runtime ambiguity `store::api_call` has to
/// resolve after the fact. This test pins the same-owner half of that rule.
#[tokio::test]
async fn api_call_slug_is_unique_across_services_for_the_same_owner() -> Result<()> {
    let db = ScratchDb::create().await?;
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let owner_id = db.create_user().await?;

    let a = sample_service(owner_id, "dup-slug-svc-a");
    let b = sample_service(owner_id, "dup-slug-svc-b");
    stores.service().create(&a).await?;
    stores.service().create(&b).await?;

    stores
        .api_call()
        .create(
            &sample_api_call(owner_id, &a.slug, "shared"),
            &BTreeSet::new(),
        )
        .await?;
    let err = stores
        .api_call()
        .create(
            &sample_api_call(owner_id, &b.slug, "shared"),
            &BTreeSet::new(),
        )
        .await
        .expect_err("a globally unique slug must reject a second service reusing it");
    assert!(
        matches!(err, StoreError::Conflict(_)),
        "got {err:?} instead"
    );

    db.teardown().await
}

fn sample_service(owner_id: uuid::Uuid, name: &str) -> Service {
    let base_url: url::Url = format!("https://{name}.example.com/").parse().unwrap();
    Service {
        scope: Scope::User(owner_id),
        slug: name.parse().unwrap(),
        base_url: base_url.clone(),
        origin_allowlist: BTreeSet::from([Origin::of(&base_url).unwrap()]),
        default_headers: Default::default(),
        timeout_ms: 5_000,
        max_concurrency: 4,
        rate_limit_per_min: None,
        max_response_bytes: 1_000_000,
    }
}

fn sample_api_call(owner_id: uuid::Uuid, service_slug: &Slug, name: &str) -> ApiCall {
    ApiCall {
        scope: Scope::User(owner_id),
        slug: name.parse().unwrap(),
        service_slug: service_slug.clone(),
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

async fn table_exists(conn: &impl ConnectionTrait, table: &str) -> Result<bool> {
    let row = conn
        .query_one(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT EXISTS (\
                SELECT 1 FROM information_schema.tables \
                WHERE table_schema = 'public' AND table_name = $1\
            ) AS present",
            [table.into()],
        ))
        .await
        .with_context(|| format!("checking whether {table:?} exists"))?
        .context("EXISTS query returned no row")?;
    row.try_get::<bool>("", "present")
        .with_context(|| format!("reading the EXISTS result for {table:?}"))
}
