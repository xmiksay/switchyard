//! A script or a command as a package of its own (roadmap Fáze 3, Rozhodnutí 3/O1; Fáze 4). A
//! script package is what a hook or schedule runs: it is planned exactly like an endpoint listing
//! only that script — its manifest's instances, endpoints and commands, its budgets, I1/I2/I5 —
//! except that there is no write ceiling: the manifest of an approved script is definer rights,
//! and nothing narrower than it is in play. A command package (`resolve::command`) is what a
//! script's `command()` and a command's test run run on.

use std::collections::BTreeMap;

use crate::model::{Access, Budgets, EndpointDef, EndpointItem, Scope, Slug};
use crate::store::{Conn, Stores};

use super::plan::{EndpointPlan, PlanKind};
use super::{ResolveError, plan_def};

/// Plans script `slug` of `scope` as a package (`EndpointPlan::kind == Script`).
pub async fn build_script_plan<C: Conn>(
    stores: &Stores<C>,
    scope: Scope,
    slug: &Slug,
) -> Result<EndpointPlan, ResolveError> {
    let package = EndpointDef {
        scope,
        slug: slug.clone(),
        items: vec![EndpointItem::Script(slug.clone())],
        write_ceiling: Access::Write,
        budgets: Budgets::default(),
        instructions: None,
        enabled: true,
        aliases: BTreeMap::new(),
    };
    // A fresh stack: the package is no endpoint, so its slug can never close a cycle.
    plan_def(stores, scope, package, PlanKind::Script, &mut Vec::new()).await
}

/// Plans a script or a command of `scope` as a package. An instance or an endpoint is no
/// package: `ScriptNotFound` / `CommandNotFound` is all a caller asking for one learns.
pub async fn build_package_plan<C: Conn>(
    stores: &Stores<C>,
    scope: Scope,
    item: &EndpointItem,
) -> Result<EndpointPlan, ResolveError> {
    match item {
        EndpointItem::Script(slug) => build_script_plan(stores, scope, slug).await,
        EndpointItem::Command(slug) => super::command::command_package(stores, scope, slug).await,
        EndpointItem::Instance(slug) | EndpointItem::Endpoint(slug) | EndpointItem::Skill(slug) => {
            Err(ResolveError::ScriptNotFound {
                script: slug.as_str().to_owned(),
            })
        }
    }
}
