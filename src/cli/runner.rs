//! `switchyard runner add|list|revoke` (roadmap Fáze 6), directly against the database — the
//! same lifecycle as `/api/runners`. `add` is the only place the CLI prints a runner token. A
//! revoke from here reaches a connected runner through the server's 5 s sweep.

use std::collections::BTreeSet;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use uuid::Uuid;

use crate::config::Config;
use crate::model::Scope;
use crate::store::Stores;

#[derive(Subcommand, Debug)]
pub enum RunnerAction {
    /// Register a runner; its token is printed once.
    Add {
        #[arg(long)]
        name: String,
        /// A space runner (runs approved space commands).
        #[arg(long, conflicts_with = "user")]
        space: bool,
        /// A personal runner of this user (email or id).
        #[arg(long)]
        user: Option<String>,
        /// Labels the runner carries, comma-separated.
        #[arg(long, value_delimiter = ',')]
        labels: Vec<String>,
    },
    List {
        #[arg(long, conflicts_with = "user")]
        space: bool,
        #[arg(long)]
        user: Option<String>,
    },
    Revoke {
        id: Uuid,
    },
}

async fn scope_of(stores: &Stores, space: bool, user: Option<&str>) -> Result<Scope> {
    match (space, user) {
        (true, _) => Ok(Scope::Space),
        (false, Some(u)) => Ok(Scope::User(crate::cli::resolve_user(stores, u).await?.id)),
        (false, None) => bail!("say --space or --user <email|id>"),
    }
}

pub async fn run(action: RunnerAction) -> Result<()> {
    let cfg = Config::from_env()?;
    let stores = crate::cli::connect_stores(&cfg).await?;
    let runners = stores.runner();
    match action {
        RunnerAction::Add {
            name,
            space,
            user,
            labels,
        } => {
            let scope = scope_of(&stores, space, user.as_deref()).await?;
            if !scope.is_space() && !cfg.runners.personal {
                bail!("personal runners are turned off (SY_PERSONAL_RUNNERS)");
            }
            let labels: BTreeSet<String> = labels.into_iter().filter(|l| !l.is_empty()).collect();
            let errors = crate::model::runner::check_labels(&labels);
            if !errors.is_empty() {
                bail!("{}", errors.join("; "));
            }
            if name.parse::<crate::model::Slug>().is_err() {
                bail!("name {name:?} must be a slug");
            }
            if name == crate::model::runner::K8S_POOL_NAME {
                bail!("name {name:?} is the k8s pool's");
            }
            let (runner, token) = runners
                .create(&name, scope, &labels, None, cfg.runners.token_ttl)
                .await
                .context("registering the runner")?;
            println!("runner {} ({})", runner.name, runner.id);
            println!("token (shown once): {token}");
            println!(
                "start: switchyard-runner daemon --server {} --token-file <file holding the token, mode 600>",
                cfg.base_url
            );
        }
        RunnerAction::List { space, user } => {
            let scope = scope_of(&stores, space, user.as_deref()).await?;
            for r in runners.list(scope).await.context("listing runners")? {
                let labels: Vec<&str> = r.labels.iter().map(String::as_str).collect();
                println!(
                    "{}  {}  [{}]  {}{}",
                    r.id,
                    r.name,
                    labels.join(","),
                    r.token_prefix,
                    if r.revoked_at.is_some() {
                        "  revoked"
                    } else {
                        ""
                    }
                );
            }
        }
        RunnerAction::Revoke { id } => {
            runners.revoke(id).await.context("revoking the runner")?;
            println!("revoked {id}; a connected daemon is dropped within seconds");
        }
    }
    Ok(())
}
