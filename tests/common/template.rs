//! The migrated template every scratch database is cloned from: migrating once per schema
//! instead of once per test. Its name carries a fingerprint of `src/migration/*.rs`, so editing
//! the baseline yields a fresh template; `make test-db-clean` drops old ones.

use anyhow::{Context, Result};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use sha2::{Digest, Sha256};
use switchyard::db;
use tokio::sync::OnceCell;

/// Serializes template creation across test processes (one per test binary).
const TEMPLATE_LOCK_KEY: i64 = 0x0A2C_0DE0_7E57;

static TEMPLATE: OnceCell<String> = OnceCell::const_new();

/// The template's name, creating it on first use. Only the name is cached, never a
/// connection: every `#[tokio::test]` runs on its own runtime.
pub async fn name(base_url: &str) -> Result<String> {
    TEMPLATE
        .get_or_try_init(|| async { ensure(base_url).await })
        .await
        .cloned()
}

fn fingerprint() -> Result<String> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/migration");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .collect();
    files.sort();
    let mut h = Sha256::new();
    for f in files {
        h.update(
            f.file_name()
                .map(|n| n.as_encoded_bytes())
                .unwrap_or_default(),
        );
        h.update(std::fs::read(&f).with_context(|| format!("reading {}", f.display()))?);
    }
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok(hex[..16].to_owned())
}

async fn exec(conn: &DatabaseConnection, sql: String) -> Result<()> {
    conn.execute(Statement::from_string(
        DatabaseBackend::Postgres,
        sql.clone(),
    ))
    .await
    .with_context(|| format!("running {sql:?}"))?;
    Ok(())
}

/// `Some(is_template)` when the database exists.
async fn state(admin: &DatabaseConnection, name: &str) -> Result<Option<bool>> {
    let row = admin
        .query_one(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT datistemplate FROM pg_database WHERE datname = $1",
            [name.into()],
        ))
        .await?;
    row.map(|r| r.try_get::<bool>("", "datistemplate"))
        .transpose()
        .context("reading pg_database")
}

async fn ensure(base_url: &str) -> Result<String> {
    let name = format!("switchyard_tpl_{}", fingerprint()?);
    let admin_url = super::with_db_name(base_url, "postgres")?;
    // One session: the lock and its unlock must reach the same backend.
    let admin = db::connect_session(&admin_url)
        .await
        .context("connecting to the admin (postgres) database")?;
    exec(
        &admin,
        format!("SELECT pg_advisory_lock({TEMPLATE_LOCK_KEY})"),
    )
    .await?;
    let built = build(&admin, base_url, &name).await;
    let unlocked = exec(
        &admin,
        format!("SELECT pg_advisory_unlock({TEMPLATE_LOCK_KEY})"),
    )
    .await;
    admin.close().await.context("closing the admin session")?;
    built?;
    unlocked?;
    Ok(name)
}

async fn build(admin: &DatabaseConnection, base_url: &str, name: &str) -> Result<()> {
    match state(admin, name).await? {
        Some(true) => return Ok(()),
        // A process died halfway through building it: start over.
        Some(false) => exec(admin, format!(r#"DROP DATABASE "{name}" WITH (FORCE)"#)).await?,
        None => {}
    }
    exec(admin, format!(r#"CREATE DATABASE "{name}""#)).await?;
    let session = db::connect_session(&super::with_db_name(base_url, name)?).await?;
    let migrated = db::run_migrations_locked(&session).await;
    session
        .close()
        .await
        .context("closing the template session")?;
    migrated.context("migrating the template")?;
    exec(
        admin,
        format!(r#"ALTER DATABASE "{name}" WITH IS_TEMPLATE true ALLOW_CONNECTIONS false"#),
    )
    .await
}
