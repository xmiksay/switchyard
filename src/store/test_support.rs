//! A minimal scratch-Postgres harness for `#[cfg(test)]` unit tests *inside* this crate —
//! needed because `store::instance`'s write methods are `pub(crate)` (I5): an
//! integration test under `tests/` is a separate crate and can't see them at all, so the
//! only place they can be exercised is a unit test here. `tests/it/common::ScratchDb` is its
//! integration-test counterpart (a template copy instead of migrating here); `#[cfg(test)]` code
//! cannot be imported by `tests/`, so the lifecycle both need (naming, creating, the owner lock,
//! the sweep, the drop guard) lives in two files, `scratch` and `scratch_owner`, that
//! `tests/it/common` includes by `#[path]`.

use anyhow::{Context, Result};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::db;

mod scratch;
mod scratch_owner;

pub(crate) struct ScratchDb {
    pub(crate) db: DatabaseConnection,
    /// Drops the database however the test ends.
    guard: scratch::Guard,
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

        // From here on, any `?` drops the database again (the guard).
        let scratch::Created { conn, url, guard } =
            scratch::create(&base_url, scratch::STORE_PREFIX, None).await?;
        let session = db::connect_session(&url).await?;
        let migrated = db::run_migrations_locked(&session).await;
        session
            .close()
            .await
            .context("closing the migration session")?;
        migrated?;

        Ok(Some(Self { db: conn, guard }))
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

    /// Closes the scratch connection and drops the database — what dropping the guard does too,
    /// without blocking the test's runtime (`scratch::Guard`).
    pub(crate) async fn teardown(self) -> Result<()> {
        let Self { db, guard } = self;
        drop(db);
        guard.release().await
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

    use super::scratch::{
        IT_PREFIX, STORE_PREFIX, is_lower_hex, like_prefix, name, owner_of, random_key,
    };
    use super::{ScratchDb, db, with_db_name};

    #[tokio::test]
    async fn dropping_the_guard_drops_its_database() {
        let Some(scratch) = ScratchDb::create().await.expect("scratch db") else {
            return;
        };
        let name = scratch.guard.name().to_owned();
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

    // `scratch`'s pure tests live here, not in the file itself: `tests/it` compiles that too.
    #[test]
    fn names_round_trip_their_owner_and_fit_an_identifier() {
        for prefix in [IT_PREFIX, STORE_PREFIX] {
            let n = name(prefix, 0x7fff_ffff);
            assert!(n.len() <= 63, "{n} is longer than a Postgres identifier");
            assert_eq!(owner_of(&n), Some(0x7fff_ffff));
            assert_eq!(owner_of(&name(prefix, 0)), Some(0));
            let key = random_key();
            assert!(key >= 0);
            assert_eq!(owner_of(&name(prefix, key)), Some(key));
        }
    }

    #[test]
    fn only_exact_scratch_names_have_an_owner() {
        let id = "0123456789abcdef0123456789abcdef";
        for other in [
            format!("switchyard_test_{id}"), // legacy: no owner, never swept
            format!("switchyard_test_0000000g_{id}"), // not hex
            format!("switchyard_test_00000001_{id}x"),
            format!("switchyard_test_0000001_{id}"),
            format!("switchyard_test_00000001_{}", id.to_uppercase()),
            format!("switchyard_tpl_00000001_{id}"),
            format!("api2mcp_test_00000001_{id}"),
            format!("xswitchyard_test_00000001_{id}"),
            "switchyard".to_owned(),
            "switchyard_test_".to_owned(),
        ] {
            assert_eq!(owner_of(&other), None, "{other}");
        }
        assert_eq!(
            owner_of(&format!("switchyard_test_0000002a_{id}")),
            Some(42)
        );
        assert_eq!(
            owner_of(&format!("switchyard_store_test_80000000_{id}")),
            None
        );
    }

    #[test]
    fn only_a_broken_session_counts_as_lost() {
        use super::scratch_owner::connection_lost;
        use sea_orm::sqlx::Error;
        let io = std::io::Error::new(std::io::ErrorKind::ConnectionReset, "reset");
        assert!(connection_lost(&Error::Io(io)));
        assert!(connection_lost(&Error::Protocol(
            "unexpected message".into()
        )));
        assert!(connection_lost(&Error::PoolClosed));
        assert!(connection_lost(&Error::WorkerCrashed));
        assert!(!connection_lost(&Error::RowNotFound));
        assert!(!connection_lost(&Error::ColumnNotFound("got".into())));
    }

    #[test]
    fn lower_hex_is_exact_in_length_and_case() {
        assert!(is_lower_hex("0123456789abcdef", 16));
        assert!(is_lower_hex("", 0));
        for (s, len) in [
            ("0123456789abcdef", 15),
            ("0123456789abcdef", 17),
            ("0123456789ABCDEF", 16),
            ("0123456789abcdeg", 16),
            ("0123456789abcde_", 16),
        ] {
            assert!(!is_lower_hex(s, len), "{s} ({len})");
        }
    }

    #[test]
    fn like_prefix_escapes_underscores() {
        assert_eq!(like_prefix("switchyard_test_"), "switchyard\\_test\\_%");
    }
}
