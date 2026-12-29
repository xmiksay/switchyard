//! The migrated template every scratch database is cloned from: migrating once per schema
//! instead of once per test. Its name carries a fingerprint of `src/migration/*.rs`, so editing
//! the baseline yields a fresh template. A process holds a shared advisory lock on the template
//! it clones from for its whole life (on the owner session, `scratch_owner::on_owner_session`),
//! and drops a stale template only when it can take that lock exclusively: nobody uses it any
//! more. That includes another checkout's template, on purpose — it is cheap to rebuild. Only a
//! template carrying [`MARKER`] is ever dropped: code from before #34 clones without taking the
//! use lock, so an unmarked (older) template may be in use unseen; `make test-db-clean` removes
//! those. A marked one may be cloned by older code too (same fingerprint), so no template is
//! swept while a legacy scratch database ([`is_legacy`]) shows that such code runs or ran. That
//! signal has gaps: an older run between finding its template and its first clone, or between
//! two clones while none of its databases exists, shows nothing — a sweep then may drop its
//! template, and its next clone fails (an error in that run, nothing lost).

use anyhow::{Context, Result};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use sha2::{Digest, Sha256};
use switchyard::db;
use tokio::sync::OnceCell;

use super::{scratch, scratch_owner};

/// Serializes template creation across test processes (one per test binary).
const TEMPLATE_LOCK_KEY: i64 = 0x0A2C_0DE0_7E57;
/// First key of the two-key advisory lock a process holds, shared, on the template it uses; the
/// second is [`template_key`].
pub const TEMPLATE_USE_CLASS: i32 = 0x5357_0002;
const PREFIX: &str = "switchyard_tpl_";
/// The database comment of a template built by code that holds its use lock while cloning.
pub const MARKER: &str = "switchyard-test-template:v2";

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

/// The use-lock key of a template name — `None` unless it is exactly `switchyard_tpl_<16 hex>`.
pub fn template_key(name: &str) -> Option<i32> {
    let fp = name.strip_prefix(PREFIX)?;
    if !scratch::is_lower_hex(fp, 16) {
        return None;
    }
    // Wrapping into i32 on purpose: any 32 bits of the fingerprint make a fine lock key.
    Some(u32::from_str_radix(&fp[..8], 16).ok()? as i32)
}

/// Sets [`MARKER`] on `name`: its users take the use lock, so a sweep may judge it.
pub async fn mark(admin: &DatabaseConnection, name: &str) -> Result<()> {
    scratch::exec(
        admin,
        &format!(r#"COMMENT ON DATABASE "{name}" IS '{MARKER}'"#),
    )
    .await
}

/// The databases named like a template that carry [`MARKER`], sorted.
async fn marked(admin: &DatabaseConnection) -> Result<Vec<String>> {
    let rows = admin
        .query_all(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT d.datname FROM pg_database d JOIN pg_shdescription s \
             ON s.objoid = d.oid AND s.classoid = 'pg_database'::regclass \
             WHERE d.datname LIKE $1 AND s.description = $2 ORDER BY d.datname",
            [scratch::like_prefix(PREFIX).into(), MARKER.into()],
        ))
        .await
        .context("listing marked templates")?;
    scratch::datnames(&rows)
}

/// An integration-test scratch name of code from before #34 — `switchyard_test_<32 hex>`, no
/// owner: that code clones its template without the use lock, so while one exists no template may
/// be judged unused. The unit tests' `switchyard_store_test_<32 hex>` does not count: that code
/// migrated each database itself and never cloned a template.
pub fn is_legacy(name: &str) -> bool {
    name.strip_prefix(scratch::IT_PREFIX)
        .is_some_and(|id| scratch::is_lower_hex(id, 32))
}

/// The legacy scratch databases ([`is_legacy`]) on the server, sorted.
pub async fn legacy_databases(admin: &DatabaseConnection) -> Result<Vec<String>> {
    let patterns = [scratch::like_prefix(scratch::IT_PREFIX)];
    let mut names = scratch::databases_like(admin, &patterns).await?;
    names.retain(|n| is_legacy(n));
    Ok(names)
}

/// Drops every [`MARKER`]ed template but `current` that no process uses (its use lock can be
/// taken exclusively) and returns their names — none while a legacy scratch database exists, as
/// older code (which takes no use lock) may then be cloning a marked template of its own
/// fingerprint. Runs under `TEMPLATE_LOCK_KEY`, so no template is being built meanwhile — and
/// every other process's first `name()` waits for the sweep to finish.
pub async fn sweep_stale(admin: &DatabaseConnection, current: &str) -> Result<Vec<String>> {
    let legacy = legacy_databases(admin).await?;
    if let Some(first) = legacy.first() {
        scratch::note(format!(
            "note: not sweeping stale test templates while {} legacy scratch database(s) exist \
             (e.g. {first}); `make test-db-clean` removes them",
            legacy.len()
        ));
        return Ok(Vec::new());
    }
    let mut dropped = Vec::new();
    for name in marked(admin).await? {
        let Some(key) = template_key(&name).filter(|_| name != current) else {
            continue;
        };
        match scratch::try_lock(admin, TEMPLATE_USE_CLASS, key).await {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => {
                scratch::note(format!(
                    "warning: could not judge stale template {name}: {e:#}"
                ));
                continue;
            }
        }
        let result = drop_template(admin, &name).await;
        if let Err(e) = scratch::unlock(admin, TEMPLATE_USE_CLASS, key).await {
            scratch::note(format!(
                "warning: could not release the use lock of {name}: {e:#}"
            ));
        }
        match result {
            Ok(()) => dropped.push(name),
            Err(e) => scratch::note(format!(
                "warning: could not drop stale template {name}: {e:#}"
            )),
        }
    }
    Ok(dropped)
}

/// Drops the template `name` (Postgres refuses to drop a template, so it is unmarked as one
/// first). No `FORCE`: a template takes no connections, and a clone in flight blocks the drop —
/// which then marks it a template again, so it stays usable for whoever is cloning it.
pub async fn drop_template(admin: &DatabaseConnection, name: &str) -> Result<()> {
    let is_template = |on: bool| format!(r#"ALTER DATABASE "{name}" WITH IS_TEMPLATE {on}"#);
    scratch::exec(admin, &is_template(false)).await?;
    let Err(e) = scratch::drop_database(admin, name, false).await else {
        return Ok(());
    };
    match scratch::exec(admin, &is_template(true)).await {
        Ok(()) => Err(e),
        Err(restore) => Err(e.context(format!(
            "{name} is left a plain database: restoring IS_TEMPLATE failed ({restore:#})"
        ))),
    }
}

/// `Some(is_template)` when the database exists.
pub async fn state(admin: &DatabaseConnection, name: &str) -> Result<Option<bool>> {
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
    let name = format!("{PREFIX}{}", fingerprint()?);
    let admin_url = super::with_db_name(base_url, "postgres")?;
    let key = template_key(&name).context("the template name is malformed")?;
    // Before the build lock: a sweeper holding the global lock never waits for this one.
    scratch_owner::on_owner_session(
        &admin_url,
        format!("SELECT pg_advisory_lock_shared({TEMPLATE_USE_CLASS}, {key})"),
    )
    .await
    .context("holding the template's use lock")?;
    // One session: the lock and its unlock must reach the same backend.
    let admin = db::connect_session(&admin_url)
        .await
        .context("connecting to the admin (postgres) database")?;
    scratch::exec(
        &admin,
        &format!("SELECT pg_advisory_lock({TEMPLATE_LOCK_KEY})"),
    )
    .await?;
    match sweep_stale(&admin, &name).await {
        Ok(dropped) if !dropped.is_empty() => {
            scratch::note(format!("dropped {} stale test template(s)", dropped.len()))
        }
        Ok(_) => {}
        Err(e) => scratch::note(format!(
            "warning: sweeping stale test templates failed: {e:#}"
        )),
    }
    let built = build(&admin, base_url, &name).await;
    let unlocked = scratch::exec(
        &admin,
        &format!("SELECT pg_advisory_unlock({TEMPLATE_LOCK_KEY})"),
    )
    .await;
    admin.close().await.context("closing the admin session")?;
    built?;
    unlocked?;
    Ok(name)
}

async fn build(admin: &DatabaseConnection, base_url: &str, name: &str) -> Result<()> {
    match state(admin, name).await? {
        // One built by older code stays unmarked: a run of that code may still be cloning it
        // without the use lock, so no later sweep may judge it (`make test-db-clean` does).
        Some(true) => return Ok(()),
        // A process died halfway through building it: start over.
        Some(false) => {
            scratch::exec(admin, &format!(r#"DROP DATABASE "{name}" WITH (FORCE)"#)).await?
        }
        None => {}
    }
    scratch::exec(admin, &format!(r#"CREATE DATABASE "{name}""#)).await?;
    let session = db::connect_session(&super::with_db_name(base_url, name)?).await?;
    let migrated = db::run_migrations_locked(&session).await;
    session
        .close()
        .await
        .context("closing the template session")?;
    migrated.context("migrating the template")?;
    // Before it is published (`IS_TEMPLATE`): every clone of a marked template holds its lock.
    mark(admin, name).await?;
    scratch::exec(
        admin,
        &format!(r#"ALTER DATABASE "{name}" WITH IS_TEMPLATE true ALLOW_CONNECTIONS false"#),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::{is_legacy, template_key};

    #[test]
    fn only_owner_less_scratch_names_are_legacy() {
        let id = "0123456789abcdef0123456789abcdef";
        assert!(is_legacy(&format!("switchyard_test_{id}")));
        for other in [
            // Pre-#34 unit tests migrated their own databases: they never cloned a template.
            format!("switchyard_store_test_{id}"),
            format!("switchyard_test_0000002a_{id}"),
            format!("switchyard_store_test_0000002a_{id}"),
            format!("switchyard_test_{}", &id[1..]),
            format!("switchyard_test_{id}0"),
            format!("switchyard_test_{}", id.to_uppercase()),
            format!("switchyard_tpl_{id}"),
            format!("api2mcp_test_{id}"),
        ] {
            assert!(!is_legacy(&other), "{other}");
        }
    }

    #[test]
    fn only_exact_template_names_have_a_key() {
        assert_eq!(template_key("switchyard_tpl_0000002a00000000"), Some(42));
        assert_eq!(template_key("switchyard_tpl_ffffffff00000000"), Some(-1));
        for other in [
            "switchyard_tpl_0000002a0000000",
            "switchyard_tpl_0000002A00000000",
            "switchyard_tpl_0000002a00000000x",
            "switchyard_test_0000002a00000000",
            "api2mcp_tpl_0000002a00000000",
        ] {
            assert_eq!(template_key(other), None, "{other}");
        }
    }
}
