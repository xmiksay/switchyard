//! A minimal scratch-Postgres harness for `#[cfg(test)]` unit tests *inside* this crate —
//! needed because `store::instance`'s write methods are `pub(crate)` (I5): an
//! integration test under `tests/` is a separate crate and can't see them at all, so the
//! only place they can be exercised is a unit test here. Deliberately a smaller duplicate of
//! `tests/it/common::ScratchDb` rather than a shared dependency between the two — `tests/` is a
//! separate compilation unit from the library and can't be imported from it. The lifecycle both
//! need (naming, the owner lock, the sweep, the drop) is one file, `scratch`, that `tests/it`
//! includes by `#[path]`.

use anyhow::{Context, Result};
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
use uuid::Uuid;

use crate::db;

// Also compiled into `tests/it` (by `#[path]`), which uses parts this crate does not.
#[allow(dead_code)]
mod scratch;

pub(crate) struct ScratchDb {
    pub(crate) db: DatabaseConnection,
    admin_url: String,
    /// `None` once dropped.
    name: Option<String>,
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
        let owner = scratch::owner(&admin_url).await?;
        let name = scratch::name(scratch::STORE_PREFIX, owner);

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
            name: Some(name),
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

    /// Closes the scratch connection and drops the database — what `Drop` does too, without
    /// blocking the test's runtime. A failure is a warning (`scratch::drop_scratch`).
    pub(crate) async fn teardown(mut self) -> Result<()> {
        std::mem::take(&mut self.db)
            .close()
            .await
            .context("closing the scratch connection")?;
        if let Some(name) = self.name.take() {
            scratch::drop_scratch(&self.admin_url, &name).await;
        }
        Ok(())
    }
}

/// A test that never reaches `teardown` (a failed assertion, a panic) still drops its database.
impl Drop for ScratchDb {
    fn drop(&mut self) {
        if let Some(name) = self.name.take() {
            drop(std::mem::take(&mut self.db));
            scratch::drop_blocking(self.admin_url.clone(), name);
        }
    }
}

fn with_db_name(url: &str, database: &str) -> Result<String> {
    let mut parsed = url::Url::parse(url)
        .with_context(|| format!("parsing {} as a URL", crate::config::redact_db_url(url)))?;
    parsed.set_path(&format!("/{database}"));
    Ok(parsed.into())
}

#[cfg(test)]
mod tests {
    use sea_orm::{ConnectionTrait, Statement};

    use super::{ScratchDb, db, with_db_name};

    #[tokio::test]
    async fn dropping_the_guard_drops_its_database() {
        let Some(scratch) = ScratchDb::create().await.expect("scratch db") else {
            return;
        };
        let name = scratch.name.clone().expect("a live scratch db has a name");
        let admin_url = with_db_name(
            &std::env::var("TEST_DATABASE_URL").expect("set: create returned Some"),
            "postgres",
        )
        .expect("admin url");
        drop(scratch);
        let admin = db::connect(&admin_url).await.expect("admin connection");
        let row = admin
            .query_one(Statement::from_sql_and_values(
                admin.get_database_backend(),
                "SELECT 1 AS one FROM pg_database WHERE datname = $1",
                [name.as_str().into()],
            ))
            .await
            .expect("pg_database");
        assert!(row.is_none(), "{name} outlived its guard");
    }
}
