//! A package's process environment for one run (roadmap Fáze 7, Fáze 12): every setup instance's
//! raw credential loaded once, the scope variables the package and its setup steps name loaded
//! from the package's own scope (one missing is `missing_var`, before anything runs), then
//! `setup::render` with the run's params; the credentials and the variables join the values the
//! output is masked against.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::{Scope, SetupStep};
use crate::resolve::plan::PlannedInstance;
use crate::runner::protocol as wire;
use crate::secret::Secret;
use crate::store::Stores;

use super::credentials::RunCredentials;

#[derive(Default)]
pub(crate) struct RenderedSetup {
    pub steps: Vec<wire::SetupStep>,
    pub mask: BTreeSet<String>,
    pub secrets: Vec<Vec<u8>>,
    /// The package's own `vars` (not its steps'), name → value, for its main process.
    pub vars: BTreeMap<String, String>,
}

/// The values of `names` in `scope`: every one must be set (`missing_var` otherwise).
pub(crate) async fn load_vars(
    stores: &Stores,
    scope: Scope,
    names: &BTreeSet<String>,
) -> Result<BTreeMap<String, Secret>, (&'static str, String)> {
    let values = stores
        .var()
        .values(scope, names)
        .await
        .map_err(|e| ("internal", format!("loading variables: {e}")))?;
    if let Some(missing) = names.iter().find(|n| !values.contains_key(*n)) {
        let where_ = if scope.is_space() {
            "the space"
        } else {
            "its owner's personal space"
        };
        return Err((
            "missing_var",
            format!("missing_var: variable {missing:?} is not set in {where_}"),
        ));
    }
    Ok(values)
}

/// The setup steps of a package of `scope` naming `vars` for its main process.
pub(crate) async fn render(
    stores: &Stores,
    scope: Scope,
    vars: &BTreeSet<String>,
    steps: &[SetupStep],
    planned: &BTreeMap<String, PlannedInstance>,
    params_env: &BTreeMap<String, String>,
    credentials: &RunCredentials,
) -> Result<RenderedSetup, (&'static str, String)> {
    let mut names = vars.clone();
    names.extend(crate::model::setup::setup_vars(steps));
    let values = load_vars(stores, scope, &names).await?;
    let mut creds = BTreeMap::new();
    let mut secrets: Vec<Vec<u8>> = values
        .values()
        .map(|v| v.expose_for_process().as_bytes().to_vec())
        .collect();
    for (name, instance) in planned {
        match credentials.raw_for(instance).await {
            Ok(secret) => {
                secrets.push(secret.expose_for_process().as_bytes().to_vec());
                creds.insert(name.clone(), secret);
            }
            Err(e) => return Err(("credential", format!("setup instance {name}: {e}"))),
        }
    }
    let (steps, mut mask) =
        crate::setup::render(steps, params_env, &creds, &values).map_err(|e| match e {
            crate::setup::RenderError::MissingVar { .. } => ("missing_var", e.to_string()),
            _ => ("invalid_args", e.to_string()),
        })?;
    let vars: BTreeMap<String, String> = vars
        .iter()
        .filter_map(|n| {
            values
                .get(n)
                .map(|v| (n.clone(), v.expose_for_process().to_owned()))
        })
        .collect();
    mask.extend(vars.keys().cloned());
    Ok(RenderedSetup {
        steps,
        mask,
        secrets,
        vars,
    })
}
