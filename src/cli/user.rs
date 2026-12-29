//! `switchyard user list|add|perms|passwd|disable|enable|delete`.
//!
//! **OIDC accounts are created by their first sign-in** (identity §2); there is no invite or
//! pre-provisioning. `add`, `perms` and `passwd` manage **local password users** — the dev/test
//! login served only with `SY_PASSWORD_LOGIN=true` (roadmap R2a/O1) — whose permission list is the
//! same claim strings an IdP would send.
//!
//! **`disable` blocks a user at once on every entry point** (identity §7): it sets `disabled_at`
//! (which the account gate, `server::principal::gate`, checks on every request) and deletes their
//! sessions, session grants and OAuth tokens. Service tokens are not deleted — the gate makes them
//! fail while the user is disabled, and `enable` brings them back (roadmap R2a/O5).

use std::io::{self, Write as _};

use anyhow::{Context, Result, bail};

use crate::cli::UserAction;
use crate::config::Config;
use crate::secret::Secret;
use crate::store::{NewUser, Stores, UserRecord};

pub async fn run(action: UserAction) -> Result<()> {
    let cfg = Config::from_env()?;
    let stores = crate::cli::connect_stores(&cfg).await?;

    match action {
        UserAction::List => list(&stores).await,
        UserAction::Add { email, perms } => {
            let password = read_new_password()?;
            validate_password(&password)?;
            add(&stores, &email, password, perms).await
        }
        UserAction::Perms { user, set } => set_perms(&stores, &user, &set).await,
        UserAction::Passwd { email } => passwd(&stores, &email).await,
        UserAction::Disable { user } => disable(&stores, &user).await.map(|_| ()),
        UserAction::Enable { user } => enable(&stores, &user).await,
        UserAction::Delete { user, force } => delete(&stores, &user, force).await,
    }
}

async fn list(stores: &Stores) -> Result<()> {
    let users = stores.user().list().await.context("listing users")?;
    if users.is_empty() {
        println!("no users");
        return Ok(());
    }
    println!(
        "{:<36}  {:<8}  {:<8}  {:<30}  perms",
        "id", "login", "state", "email"
    );
    for u in users {
        println!(
            "{:<36}  {:<8}  {:<8}  {:<30}  {}",
            u.id,
            if u.has_password { "password" } else { "oidc" },
            if u.disabled_at.is_some() {
                "disabled"
            } else {
                "active"
            },
            u.email.as_deref().unwrap_or("-"),
            u.permissions.join(",")
        );
    }
    Ok(())
}

async fn add(stores: &Stores, email: &str, password: Secret, perms: Vec<String>) -> Result<()> {
    stores
        .user()
        .create(NewUser {
            email: email.to_owned(),
            password,
            perms,
        })
        .await
        .with_context(|| format!("creating {email:?}"))?;
    println!("created password user {email} (served only with SY_PASSWORD_LOGIN=true)");
    Ok(())
}

async fn set_perms(stores: &Stores, user: &str, perms: &[String]) -> Result<()> {
    let found = crate::cli::resolve_user(stores, user).await?;
    if !found.has_password {
        bail!(
            "{user:?} signs in with OIDC; its permissions come from the IdP claim, not from here"
        );
    }
    stores
        .user()
        .set_permissions(found.id, perms)
        .await
        .context("storing permissions")?;
    println!(
        "permissions of {} set to {}",
        found.label(),
        perms.join(",")
    );
    Ok(())
}

async fn passwd(stores: &Stores, email: &str) -> Result<()> {
    let new_password = read_new_password()?;
    validate_password(&new_password)?;
    stores
        .user()
        .set_password(email, &new_password)
        .await
        .with_context(|| format!("setting password for {email:?} (a password user)"))?;
    println!("password updated for {email}");
    Ok(())
}

/// What `disable` removed, for the operator and the tests.
#[derive(Debug, Default, PartialEq, Eq)]
struct Revoked {
    sessions: u64,
    grants: u64,
    oauth_tokens: u64,
}

async fn disable(stores: &Stores, user: &str) -> Result<Revoked> {
    let found: UserRecord = crate::cli::resolve_user(stores, user).await?;
    stores
        .user()
        .set_disabled(found.id, true)
        .await
        .context("disabling")?;
    let revoked = Revoked {
        sessions: stores.session().delete_for_user(found.id).await?,
        grants: stores.grant().delete_for_user(found.id).await?,
        oauth_tokens: stores.oauth().delete_all_for_user(found.id).await?,
    };
    println!(
        "disabled {} — removed {} session(s), {} grant(s), {} OAuth token(s); service tokens \
         are blocked until `user enable`",
        found.label(),
        revoked.sessions,
        revoked.grants,
        revoked.oauth_tokens
    );
    Ok(revoked)
}

async fn enable(stores: &Stores, user: &str) -> Result<()> {
    let found = crate::cli::resolve_user(stores, user).await?;
    stores
        .user()
        .set_disabled(found.id, false)
        .await
        .context("enabling")?;
    println!("enabled {}", found.label());
    Ok(())
}

async fn delete(stores: &Stores, user: &str, force: bool) -> Result<()> {
    let found = crate::cli::resolve_user(stores, user).await?;
    let total = stores.user().list().await.context("listing users")?.len();
    last_user_guard(total, force).with_context(|| format!("refusing to delete {user:?}"))?;
    stores
        .user()
        .delete(found.id)
        .await
        .with_context(|| format!("deleting {user:?}"))?;
    println!("deleted {}", found.label());
    Ok(())
}

/// Refuses to delete the last remaining user without `force`.
fn last_user_guard(total: usize, force: bool) -> Result<()> {
    if total <= 1 && !force {
        bail!("this is the last remaining user — pass --force to delete it anyway");
    }
    Ok(())
}

/// `SY_CLI_PASSWORD` for scripted use, else an (unmasked) stdin prompt.
fn read_new_password() -> Result<Secret> {
    if let Ok(v) = std::env::var("SY_CLI_PASSWORD")
        && !v.is_empty()
    {
        return Ok(Secret::from_raw(v));
    }
    print!("new password: ");
    io::stdout().flush().context("flushing prompt")?;
    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .context("reading password from stdin")?;
    // Trimmed in place rather than copied (stdin's own buffers may still hold the bytes).
    line.truncate(line.trim_end_matches(['\r', '\n']).len());
    Ok(Secret::from_raw(line))
}

fn validate_password(password: &Secret) -> Result<()> {
    if password.expose_for_hashing().len() < 8 {
        bail!("password must be at least 8 characters");
    }
    Ok(())
}

#[cfg(test)]
#[path = "user_tests.rs"]
mod tests;
