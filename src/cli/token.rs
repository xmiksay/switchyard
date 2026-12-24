//! `switchyard token mint|list|revoke` — service-token lifecycle management, run directly
//! against the database (`server::api::tokens` is the same lifecycle over HTTP, session-
//! authenticated, for a signed-in user to self-serve). `mint` is the only place in the CLI
//! allowed to print a plaintext token — `list` never prints anything secret, since
//! [`crate::store::ServiceTokenRecord`] has nowhere to put one.
//!
//! `mint`/`list` default to the sole existing user and need `--owner <email|id>` once there is
//! more than one. A token acts with its owner's current permissions (re-checked on every use,
//! `server::principal`), narrowed to `--endpoint` when given at least once.

use std::collections::BTreeSet;

use anyhow::{Context, Result, bail};
use chrono::{Duration, Utc};
use uuid::Uuid;

use crate::cli::TokenAction;
use crate::config::Config;
use crate::model::Slug;
use crate::store::{StoreError, Stores, UserRecord};

pub async fn run(action: TokenAction) -> Result<()> {
    let cfg = Config::from_env()?;
    let stores = crate::cli::connect_stores(&cfg).await?;

    match action {
        TokenAction::Mint {
            label,
            endpoints,
            expires_in_days,
            space: true,
            ..
        } => mint_space(&stores, label, endpoints, expires_in_days).await,
        TokenAction::Mint {
            label,
            owner,
            endpoints,
            expires_in_days,
            control_plane,
            space: false,
        } => {
            mint(
                &stores,
                label,
                owner,
                endpoints,
                expires_in_days,
                control_plane,
            )
            .await
        }
        TokenAction::List { space: true, .. } => {
            let tokens = stores
                .service_token()
                .list_space()
                .await
                .context("listing space tokens")?;
            print_tokens("the space", tokens);
            Ok(())
        }
        TokenAction::List { owner, .. } => list(&stores, owner).await,
        TokenAction::Revoke { id } => revoke(&stores, &id).await,
    }
}

async fn mint(
    stores: &Stores,
    label: String,
    owner: Option<String>,
    endpoints: Vec<String>,
    expires_in_days: Option<i64>,
    control_plane: bool,
) -> Result<()> {
    let owner = resolve_owner(stores, owner.as_deref()).await?;
    let endpoints = parse_endpoints(&endpoints)?;
    let expires_at = expires_in_days
        .map(|days| {
            Duration::try_days(days)
                .map(|d| Utc::now() + d)
                .ok_or_else(|| anyhow::anyhow!("{days} days is out of range"))
        })
        .transpose()?;
    let minted = stores
        .service_token()
        .mint(owner.id, label, expires_at, endpoints, control_plane)
        .await
        .context("minting service token")?;

    println!("token minted — this plaintext is shown once and cannot be recovered:");
    println!();
    println!("  {}", minted.plaintext);
    println!();
    println!("id:            {}", minted.record.id);
    println!("owner:         {}", owner.label());
    println!("label:         {}", minted.record.label);
    println!(
        "endpoints:     {}",
        format_endpoints(&minted.record.endpoints)
    );
    println!("control_plane: {}", minted.record.control_plane);
    Ok(())
}

async fn mint_space(
    stores: &Stores,
    label: String,
    endpoints: Vec<String>,
    expires_in_days: Option<i64>,
) -> Result<()> {
    let Some(days) = expires_in_days else {
        bail!("a space token must expire: pass --expires-in-days");
    };
    let endpoints = parse_endpoints(&endpoints)?;
    let expires_at = Duration::try_days(days)
        .map(|d| Utc::now() + d)
        .ok_or_else(|| anyhow::anyhow!("{days} days is out of range"))?;
    let minted = stores
        .service_token()
        .mint_space(None, label, expires_at, endpoints)
        .await
        .context("minting space token")?;
    println!("space token minted — this plaintext is shown once and cannot be recovered:");
    println!();
    println!("  {}", minted.plaintext);
    println!();
    println!("id:         {}", minted.record.id);
    println!("label:      {}", minted.record.label);
    println!("endpoints:  {}", format_endpoints(&minted.record.endpoints));
    println!("expires_at: {}", expires_at.to_rfc3339());
    Ok(())
}

fn parse_endpoints(endpoints: &[String]) -> Result<BTreeSet<Slug>> {
    endpoints
        .iter()
        .map(|s| {
            s.parse()
                .with_context(|| format!("{s:?} is not a valid endpoint slug"))
        })
        .collect()
}

async fn list(stores: &Stores, owner: Option<String>) -> Result<()> {
    let owner = resolve_owner(stores, owner.as_deref()).await?;
    let tokens = stores
        .service_token()
        .list_for_owner(owner.id)
        .await
        .context("listing service tokens")?;
    print_tokens(&owner.label(), tokens);
    Ok(())
}

fn print_tokens(whose: &str, tokens: Vec<crate::store::ServiceTokenRecord>) {
    if tokens.is_empty() {
        println!("no service tokens for {whose}");
        return;
    }

    println!(
        "{:<36}  {:<8}  {:<20}  {:<8}  {:<20}  {:<7}  created_at",
        "id", "prefix", "label", "status", "endpoints", "control"
    );
    for t in tokens {
        let status = if t.revoked_at.is_some() {
            "revoked"
        } else if t.expires_at.is_some_and(|e| e <= Utc::now()) {
            "expired"
        } else {
            "active"
        };
        println!(
            "{:<36}  {:<8}  {:<20}  {:<8}  {:<20}  {:<7}  {}",
            t.id,
            t.token_prefix,
            t.label,
            status,
            format_endpoints(&t.endpoints),
            t.control_plane,
            t.created_at.to_rfc3339(),
        );
    }
}

/// `"*"` for an unrestricted token (the empty-grant-list default), else a comma-joined slug
/// list — matches the wire contract's own "empty means every endpoint" convention
/// (`server::api::tokens`).
fn format_endpoints(endpoints: &BTreeSet<Slug>) -> String {
    if endpoints.is_empty() {
        return "*".to_owned();
    }
    endpoints
        .iter()
        .map(Slug::as_str)
        .collect::<Vec<_>>()
        .join(",")
}

async fn revoke(stores: &Stores, id: &str) -> Result<()> {
    let uuid = Uuid::parse_str(id).with_context(|| format!("{id:?} is not a valid token id"))?;
    match stores.service_token().revoke(uuid).await {
        Ok(()) => {
            println!("token {uuid} revoked");
            Ok(())
        }
        Err(StoreError::NotFound) => bail!("no such token: {uuid}"),
        Err(e) => Err(e.into()),
    }
}

/// Resolves `--owner <email|id>` when given, else falls back to the sole user account.
async fn resolve_owner(stores: &Stores, owner: Option<&str>) -> Result<UserRecord> {
    if let Some(owner) = owner {
        return crate::cli::resolve_user(stores, owner).await;
    }
    let mut users = stores.user().list().await.context("listing users")?;
    match users.len() {
        0 => bail!("no users exist yet — sign in once, or `switchyard user add` for dev"),
        1 => Ok(users.remove(0)),
        _ => bail!("more than one user exists — pass --owner <email|id> to disambiguate"),
    }
}

// No unit tests: every function here is a thin, database-backed delegation to `store::` methods
// (already unit- and integration-tested on their own) plus `println!` formatting. Covered
// end-to-end by `tests/store.rs`'s service-token round trip and `tests/auth.rs`.
