//! A package's setup steps for one run (roadmap Fáze 7): every instance's raw credential loaded
//! once (like `env_from`), then `setup::render` with the run's params; the credentials join the
//! values the output is masked against.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::SetupStep;
use crate::resolve::plan::PlannedInstance;
use crate::runner::protocol as wire;

use super::credentials::RunCredentials;

#[derive(Default)]
pub(crate) struct RenderedSetup {
    pub steps: Vec<wire::SetupStep>,
    pub mask: BTreeSet<String>,
    pub secrets: Vec<Vec<u8>>,
}

pub(crate) async fn render(
    steps: &[SetupStep],
    planned: &BTreeMap<String, PlannedInstance>,
    params_env: &BTreeMap<String, String>,
    credentials: &RunCredentials,
) -> Result<RenderedSetup, (&'static str, String)> {
    let mut creds = BTreeMap::new();
    let mut secrets = Vec::new();
    for (name, instance) in planned {
        match credentials.raw_for(instance).await {
            Ok(secret) => {
                secrets.push(secret.expose_for_process().as_bytes().to_vec());
                creds.insert(name.clone(), secret);
            }
            Err(e) => return Err(("credential", format!("setup instance {name}: {e}"))),
        }
    }
    let (steps, mask) = crate::setup::render(steps, params_env, &creds)
        .map_err(|e| ("invalid_args", e.to_string()))?;
    Ok(RenderedSetup {
        steps,
        mask,
        secrets,
    })
}
