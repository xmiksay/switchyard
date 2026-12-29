//! The `switchyard` command line.
//!
//! Subcommands are the local-process entry points for everything an agent must never be able to
//! do: importing definitions, minting and revoking tokens, managing users, running migrations.
//! Authorizations and instances (the I5 credential-to-origin binding) are deliberately absent:
//! they are created and changed only through a signed-in session (`server::api`).

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};

pub mod call;
pub mod migrate;
pub mod pack;
pub mod plugin;
pub mod runner;
pub mod script;
pub mod secrets;
pub mod serve;
pub mod token;
pub mod user;

#[derive(Parser, Debug)]
#[command(name = "switchyard", version = crate::version::LONG_VERSION, about = "MCP Tool Factory")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Run the HTTP server: MCP data plane, OAuth AS, read-write admin JSON API and the
    /// embedded SPA.
    Serve,
    /// Apply, roll back or inspect database migrations.
    Migrate {
        #[command(subcommand)]
        action: MigrateAction,
    },
    /// Execute a single api_call and print both the raw and the projected response.
    Call {
        /// api_call slug.
        name: String,
        /// Repeatable `key=value` argument.
        #[arg(long = "arg", value_name = "KEY=VALUE")]
        args: Vec<String>,
        /// Also print the unprojected upstream response.
        #[arg(long)]
        raw: bool,
        /// Endpoint to resolve the tool against (in whichever scope it lives). Defaults to
        /// `"default"`.
        #[arg(long)]
        endpoint: Option<String>,
    },
    /// Execute a script.
    Script {
        #[command(subcommand)]
        action: ScriptAction,
    },
    /// Write a YAML pack for an endpoint to stdout.
    Export {
        /// The endpoint's slug; slugs are unique across every scope.
        #[arg(long)]
        endpoint: String,
    },
    /// Import a YAML pack into the space (as drafts an approver approves in the UI) or into one
    /// user's personal space (last write wins; personal objects have no versions).
    #[command(group = clap::ArgGroup::new("target").required(true).args(["space", "user"]))]
    Import {
        path: std::path::PathBuf,
        /// Validate and report without writing.
        #[arg(long)]
        dry_run: bool,
        /// Import into the shared space.
        #[arg(long)]
        space: bool,
        /// Import into this user's personal space (email or id).
        #[arg(long)]
        user: Option<String>,
    },
    /// The built-in plugins: list them, or install / update one into the space as drafts.
    Plugin {
        #[command(subcommand)]
        action: PluginAction,
    },
    /// Manage runners (Fáze 6): register, list, revoke.
    Runner {
        #[command(subcommand)]
        action: runner::RunnerAction,
    },
    /// Manage service tokens.
    Token {
        #[command(subcommand)]
        action: TokenAction,
    },
    /// Manage user accounts.
    User {
        #[command(subcommand)]
        action: UserAction,
    },
    /// Inspect and rotate the keys sealing every secret column.
    Secrets {
        #[command(subcommand)]
        action: SecretsAction,
    },
}

#[derive(Subcommand, Debug)]
pub enum PluginAction {
    /// The catalog and what is installed: versions, status, pending drafts, missing config.
    List,
    /// Install or update a built-in plugin as drafts (approve them in the UI). Takes no
    /// secrets: an admin fills them in the UI.
    Install {
        name: String,
        /// Report what would change without writing.
        #[arg(long)]
        dry_run: bool,
        /// A non-secret parameter (`base_url=https://gitlab.example.com`); repeatable.
        #[arg(long = "param", value_name = "KEY=VALUE")]
        params: Vec<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum SecretsAction {
    /// Count sealed values per column and key id.
    Status,
    /// Re-seal every value not under the active key (the first in `SY_SECRET_KEYS`).
    Rotate {
        /// Report what would change without writing.
        #[arg(long)]
        dry_run: bool,
        /// Rows per batch.
        #[arg(long, default_value_t = 500)]
        batch: u64,
    },
}

#[derive(Subcommand, Debug)]
pub enum ScriptAction {
    /// Run a script and print its result.
    Run {
        /// script slug.
        name: String,
        /// Repeatable `key=value` argument.
        #[arg(long = "arg", value_name = "KEY=VALUE")]
        args: Vec<String>,
        /// Endpoint to resolve the tool against (in whichever scope it lives). Defaults to
        /// `"default"`.
        #[arg(long)]
        endpoint: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum MigrateAction {
    Up,
    Down { steps: Option<u32> },
    Status,
}

#[derive(Subcommand, Debug)]
pub enum TokenAction {
    /// Mint a token. The plaintext is printed once and never stored.
    Mint {
        #[arg(long)]
        label: String,
        /// The token's owner (email or id); it acts with their current permissions. Defaults
        /// to the sole user account when omitted.
        #[arg(long)]
        owner: Option<String>,
        /// Restrict the token to this endpoint slug; repeatable. Omit to reach every endpoint
        /// the owner's permissions allow.
        #[arg(long = "endpoint")]
        endpoints: Vec<String>,
        /// Expire the token after this many days. Omit for a token that never expires.
        #[arg(long)]
        expires_in_days: Option<i64>,
        /// Mint a control-plane token (bare `POST /mcp`, the definition-authoring factory) with
        /// the owner's full rights — an explicit opt-in, off by default, never with `--endpoint`.
        #[arg(long, conflicts_with = "endpoints")]
        control_plane: bool,
        /// Mint a space system token instead (roadmap 2d): no owner, exactly the space
        /// endpoints named by `--endpoint` (at least one), `--expires-in-days` required.
        #[arg(long, conflicts_with_all = ["owner", "control_plane"])]
        space: bool,
    },
    List {
        #[arg(long)]
        owner: Option<String>,
        /// List the space system tokens instead.
        #[arg(long, conflicts_with = "owner")]
        space: bool,
    },
    Revoke {
        id: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum UserAction {
    List,
    /// Create a local password user — the dev/test login, served only with
    /// `SY_PASSWORD_LOGIN=true`. OIDC users are created by their first sign-in, never here. The
    /// password comes from `SY_CLI_PASSWORD`, else a stdin prompt — never an argument, which `ps`
    /// and the derived `Debug` would show.
    Add {
        email: String,
        /// Comma-separated permission claims, e.g. `member,admin` or
        /// `member,endpoint.demo.call`. Same strings as the IdP claim.
        #[arg(long, value_delimiter = ',', default_value = "member")]
        perms: Vec<String>,
    },
    /// Replace a password user's permission list.
    Perms {
        /// Email or id.
        user: String,
        #[arg(long, value_delimiter = ',', required = true)]
        set: Vec<String>,
    },
    Passwd {
        email: String,
    },
    /// Block a user at once: login, sessions, grants, OAuth tokens and service tokens. Sessions,
    /// grants and OAuth tokens are deleted; service tokens only stop working (`enable` revives
    /// them).
    Disable {
        /// Email or id.
        user: String,
    },
    /// Undo `disable`: the user may sign in again and their service tokens work again.
    Enable {
        /// Email or id.
        user: String,
    },
    /// Delete a user and everything they own. Refused on the last remaining user unless
    /// `--force`.
    Delete {
        /// Email or id.
        user: String,
        #[arg(long)]
        force: bool,
    },
}

pub async fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Command::Serve => serve::run().await,
        Command::Migrate { action } => migrate::run(action).await,
        Command::Call {
            name,
            args,
            raw,
            endpoint,
        } => call::run(&name, &args, raw, endpoint.as_deref()).await,
        Command::Script { action } => match action {
            ScriptAction::Run {
                name,
                args,
                endpoint,
            } => script::run(&name, &args, endpoint.as_deref()).await,
        },
        Command::Export { endpoint } => pack::export(&endpoint).await,
        Command::Import {
            path,
            dry_run,
            space: _,
            user,
        } => pack::import(&path, dry_run, user.as_deref()).await,
        Command::Plugin { action } => plugin::run(action).await,
        Command::Runner { action } => runner::run(action).await,
        Command::Token { action } => token::run(action).await,
        Command::User { action } => user::run(action).await,
        Command::Secrets { action } => secrets::run(action).await,
    }
}

/// Connects with the process configuration: the database and the secret backend (the keyring).
pub(crate) async fn connect_stores(cfg: &crate::config::Config) -> Result<crate::store::Stores> {
    let conn = crate::db::connect(cfg.database_url.expose_for_connection()).await?;
    Ok(crate::store::Stores::new(
        conn,
        std::sync::Arc::new(cfg.keyring.clone()),
    ))
}

/// Resolves a `--user`/`--owner` argument (email or id). An email shared by several accounts
/// (OIDC emails are informational) is an error naming the ids.
pub(crate) async fn resolve_user(
    stores: &crate::store::Stores,
    email_or_id: &str,
) -> Result<crate::store::UserRecord> {
    match stores.user().find(email_or_id).await {
        Ok(user) => Ok(user),
        Err(crate::store::StoreError::NotFound) => bail!("no such user: {email_or_id:?}"),
        Err(e) => Err(e).with_context(|| format!("looking up user {email_or_id:?}")),
    }
}

pub fn parse_args(pairs: &[String]) -> Result<serde_json::Map<String, serde_json::Value>> {
    let mut out = serde_json::Map::new();
    for p in pairs {
        let Some((k, v)) = p.split_once('=') else {
            bail!("--arg must be KEY=VALUE, got {p:?}");
        };
        let value = serde_json::from_str(v).unwrap_or_else(|_| serde_json::Value::String(v.into()));
        out.insert(k.to_string(), value);
    }
    Ok(out)
}

/// Re-reads `--arg` values against the parameters they will actually bind to.
///
/// [`parse_args`] has to guess: it tries JSON so `--arg limit=10` is a number, and falls back to a
/// string. That guess is wrong exactly when a `string`-typed parameter is given a bare numeric or
/// boolean-looking value — `--arg id=3` becomes the number `3` and is then correctly rejected by
/// `schema::bind_args`, which is baffling from a shell where everything is text anyway.
///
/// The narrowing is deliberately one-directional and lives here rather than in `schema::coerce`.
/// A model sending `3` for a `string` parameter should still be told so: it had a typed schema in
/// front of it and ignored it. A person typing at a shell had no such thing.
pub fn retype_args_for_params(
    params: &[crate::model::Param],
    args: &mut serde_json::Map<String, serde_json::Value>,
) {
    for p in params {
        if p.ty != crate::model::ParamType::String {
            continue;
        }
        let Some(value) = args.get_mut(&p.name) else {
            continue;
        };
        let restated = match value {
            serde_json::Value::Number(n) => Some(n.to_string()),
            serde_json::Value::Bool(b) => Some(b.to_string()),
            _ => None,
        };
        if let Some(text) = restated {
            *value = serde_json::Value::String(text);
        }
    }
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
