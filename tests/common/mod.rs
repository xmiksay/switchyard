//! Scratch-Postgres harness shared by integration tests. `#[allow(dead_code)]` at the
//! crate root of this module: later test binaries (http_upstream, redaction, ...) will use
//! helpers this one does not, and each `tests/*.rs` file compiles as its own crate, so an
//! unused item here would otherwise warn per binary that doesn't need it yet.
#![allow(dead_code)]

use anyhow::{Context, Result};
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
use switchyard::db;
use uuid::Uuid;

/// A scratch Postgres database created for one test. `TEST_DATABASE_URL` is required: a test
/// that silently skipped without it would read as passed (`make test-int` checks it up front).
pub struct ScratchDb {
    pub conn: DatabaseConnection,
    /// The scratch database's own URL, for a test that needs a connection of its own.
    pub url: String,
    admin_url: String,
    name: String,
}

impl ScratchDb {
    /// Reads `TEST_DATABASE_URL`, creates `switchyard_test_<uuid>` on the same server as a copy
    /// of the migrated template ([`template`]) and connects to it. Fails when the env var is
    /// unset or blank.
    pub async fn create() -> Result<Option<Self>> {
        let base_url = std::env::var("TEST_DATABASE_URL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .context("TEST_DATABASE_URL is required for the integration tests")?;

        let admin_url = with_db_name(&base_url, "postgres")?;
        let name = format!("switchyard_test_{}", Uuid::new_v4().simple());
        let template = template::name(&base_url).await?;

        let admin = db::connect(&admin_url)
            .await
            .context("connecting to the admin (postgres) database")?;
        admin
            .execute(Statement::from_string(
                admin.get_database_backend(),
                format!(r#"CREATE DATABASE "{name}" TEMPLATE "{template}""#),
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

        Ok(Some(Self {
            conn,
            url: scratch_url,
            admin_url,
            name,
        }))
    }

    /// Runs every migration, exactly the path the server takes at startup — a no-op on a copy
    /// of the template, kept so a test states the schema it relies on.
    pub async fn migrate_up(&self) -> Result<()> {
        let session = db::connect_session(&self.url).await?;
        let migrated = db::run_migrations_locked(&session).await;
        session
            .close()
            .await
            .context("closing the migration session")?;
        migrated
    }

    /// Creates a throwaway user and returns its id — every owned aggregate (`services`,
    /// `instances`, `api_calls`, `scripts`, `endpoints`, `runs`) needs a real `owner_id`
    /// FK target, and most integration tests have no session/CLI caller to derive one from.
    pub async fn create_user(&self) -> Result<Uuid> {
        self.create_user_with(&["member"]).await
    }

    /// A user holding exactly these permission claims (a local-password user: its list is
    /// authoritative and never expires, so tests need no IdP).
    pub async fn create_user_with(&self, perms: &[&str]) -> Result<Uuid> {
        let email = format!("{}@example.com", Uuid::new_v4());
        let user = switchyard::store::UserStore::new(self.conn.clone())
            .create(switchyard::store::NewUser {
                email,
                password: "correct horse battery staple".to_owned(),
                perms: perms.iter().map(|p| p.to_string()).collect(),
            })
            .await
            .context("creating scratch user")?;
        Ok(user.id)
    }

    /// A session cookie header value (`sy_session=…`) for `user_id`.
    pub async fn session_cookie(&self, user_id: Uuid) -> Result<String> {
        let token = switchyard::server::auth::create_session(
            &self.conn,
            user_id,
            None,
            std::time::Duration::from_secs(3600),
        )
        .await?;
        Ok(format!(
            "{}={token}",
            switchyard::server::auth::SESSION_COOKIE_NAME
        ))
    }

    /// An `AppState` over this database with `cfg` and a loopback-friendly upstream pool.
    pub fn app_state(&self, cfg: switchyard::config::Config) -> switchyard::server::AppState {
        use std::sync::Arc;
        switchyard::server::AppState::new(
            self.conn.clone(),
            Arc::new(cfg),
            Arc::new(switchyard::http::UpstreamPool::new(
                Arc::new(switchyard::http::StaticDns::new()),
                switchyard::http::SsrfPolicy {
                    allow_loopback: true,
                },
            )),
            Arc::new(switchyard::resolve::PlanCache::new()),
        )
        .expect("building the app state")
    }

    /// Closes the scratch connection and drops the database. Must be called explicitly —
    /// a `Drop` impl can't run the required `async` `DROP DATABASE`.
    ///
    /// Cleanup failure is a warning, not a test failure. By the time this runs the test's
    /// assertions have already passed, so turning a green test red over a disposable,
    /// uniquely-named database would be pure noise. `WITH (FORCE)` terminates every backend
    /// still attached, which intermittently trips "permission denied to terminate process"
    /// when one of them is not owned by our role (an autovacuum worker, say) — hence the
    /// retries and the soft landing.
    pub async fn teardown(self) -> Result<()> {
        self.conn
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

/// Replace the trailing `/<database>` path of a Postgres URL, keeping the rest
/// (credentials, host, port, query string) intact.
fn with_db_name(url: &str, database: &str) -> Result<String> {
    let mut parsed = url::Url::parse(url).with_context(|| format!("parsing {url:?} as a URL"))?;
    parsed.set_path(&format!("/{database}"));
    Ok(parsed.into())
}

/// Creates `<service>-inst`, an authorization-less instance over `service` (in the service's own
/// scope, bound to its origin), and returns its slug — what an endpoint item or a script manifest
/// names.
pub async fn instance_for(
    stores: &switchyard::store::Stores,
    service: &switchyard::model::Service,
) -> Result<switchyard::model::Slug> {
    let slug: switchyard::model::Slug = format!("{}-inst", service.slug.as_str())
        .parse()
        .context("instance slug")?;
    stores
        .instance()
        .create_without_authorization(&switchyard::model::Instance {
            scope: service.scope,
            slug: slug.clone(),
            service_slug: Some(service.slug.clone()),
            authorization: None,
            scopes: Vec::new(),
            audience: None,
            bound_origin: switchyard::model::Origin::of(&service.base_url)
                .context("service origin")?,
        })
        .await
        .context("creating the instance")?;
    Ok(slug)
}

/// The slug [`instance_for`] gives the instance over `service_slug`.
pub fn inst(service_slug: &switchyard::model::Slug) -> switchyard::model::Slug {
    format!("{}-inst", service_slug.as_str())
        .parse()
        .expect("an instance slug derived from a valid slug")
}

#[cfg(test)]
mod tests {
    use super::with_db_name;

    #[test]
    fn db_name_replacement_keeps_credentials_and_host() {
        let got =
            with_db_name("postgres://u:p@host:5432/orig?sslmode=disable", "postgres").unwrap();
        assert_eq!(got, "postgres://u:p@host:5432/postgres?sslmode=disable");
    }
}

mod template;
pub mod versions;
