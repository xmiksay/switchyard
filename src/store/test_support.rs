//! A minimal scratch-Postgres harness for `#[cfg(test)]` unit tests *inside* this crate —
//! needed because `store::instance`'s write methods are `pub(crate)` (I5): an
//! integration test under `tests/` is a separate crate and can't see them at all, so the
//! only place they can be exercised is a unit test here. Deliberately a smaller duplicate of
//! `tests/common::ScratchDb` rather than a shared dependency between the two — `tests/` is a
//! separate compilation unit from the library and can't be imported from it.

use anyhow::{Context, Result};
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
use uuid::Uuid;

use crate::db;

pub(crate) struct ScratchDb {
    pub(crate) db: DatabaseConnection,
    admin_url: String,
    name: String,
}

impl ScratchDb {
    /// `Ok(None)` when `TEST_DATABASE_URL` is unset/blank — every caller must check this and
    /// return early, exactly like `tests/common::ScratchDb::create`.
    pub(crate) async fn create() -> Result<Option<Self>> {
        let Some(base_url) = std::env::var("TEST_DATABASE_URL")
            .ok()
            .filter(|v| !v.trim().is_empty())
        else {
            return Ok(None);
        };

        let admin_url = with_db_name(&base_url, "postgres")?;
        let name = format!("switchyard_store_test_{}", Uuid::new_v4().simple());

        let admin = db::connect(&admin_url)
            .await
            .context("connecting to the admin (postgres) database")?;
        admin
            .execute(Statement::from_string(
                admin.get_database_backend(),
                format!(r#"CREATE DATABASE "{name}""#),
            ))
            .await
            .with_context(|| format!("creating scratch database {name}"))?;
        admin
            .close()
            .await
            .context("closing the admin connection")?;

        let scratch_url = with_db_name(&base_url, &name)?;
        let conn = db::connect(&scratch_url)
            .await
            .with_context(|| format!("connecting to scratch database {name}"))?;
        let session = db::connect_session(&scratch_url).await?;
        let migrated = db::run_migrations_locked(&session).await;
        session
            .close()
            .await
            .context("closing the migration session")?;
        migrated?;

        Ok(Some(Self {
            db: conn,
            admin_url,
            name,
        }))
    }

    /// Creates a throwaway user and returns its id — every owned aggregate (`services`,
    /// `instances`, `api_calls`, `scripts`, `endpoints`, `runs`) needs a real
    /// `owner_id` FK target, and unit tests in this crate have no session/CLI caller to
    /// derive one from.
    pub(crate) async fn create_user(&self) -> Result<Uuid> {
        let email = format!("{}@example.com", Uuid::new_v4());
        let user = crate::store::UserStore::new(self.db.clone())
            .create(crate::store::NewUser {
                email,
                password: crate::secret::Secret::for_tests("correct horse battery staple"),
                perms: vec!["member".to_owned()],
            })
            .await
            .context("creating scratch user")?;
        Ok(user.id)
    }

    /// A [`crate::store::Stores`] over this database with the public test keyring.
    pub(crate) fn stores(&self) -> crate::store::Stores {
        crate::store::Stores::new(
            self.db.clone(),
            std::sync::Arc::new(crate::secret::Keyring::for_tests()),
        )
    }

    /// Cleanup failure is a warning, not a test failure — same reasoning as the integration
    /// harness in `tests/common`: `WITH (FORCE)` intermittently trips "permission denied to
    /// terminate process" when a backend on the scratch db is not owned by our role (an
    /// autovacuum worker, say), and the test's assertions have already passed by then.
    pub(crate) async fn teardown(self) -> Result<()> {
        self.db
            .close()
            .await
            .context("closing the scratch connection")?;
        let admin = db::connect(&self.admin_url)
            .await
            .context("reconnecting to the admin (postgres) database to drop the scratch db")?;
        let stmt = format!(r#"DROP DATABASE IF EXISTS "{}" WITH (FORCE)"#, self.name);
        let mut last_err = None;
        for attempt in 0..3 {
            match admin
                .execute(Statement::from_string(admin.get_database_backend(), &stmt))
                .await
            {
                Ok(_) => return Ok(()),
                Err(e) => {
                    last_err = Some(e);
                    tokio::time::sleep(std::time::Duration::from_millis(50 * (attempt + 1))).await;
                }
            }
        }
        eprintln!(
            "warning: could not drop scratch database {} ({}); it is disposable and safe to \
             remove by hand",
            self.name,
            last_err.map(|e| e.to_string()).unwrap_or_default()
        );
        Ok(())
    }
}

fn with_db_name(url: &str, database: &str) -> Result<String> {
    let mut parsed = url::Url::parse(url)
        .with_context(|| format!("parsing {} as a URL", crate::config::redact_db_url(url)))?;
    parsed.set_path(&format!("/{database}"));
    Ok(parsed.into())
}
