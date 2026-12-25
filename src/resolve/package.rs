//! A script as a package of its own (roadmap Fáze 3, Rozhodnutí 3/O1): what a hook or schedule
//! runs. It is planned exactly like an endpoint listing only that script — its manifest's
//! instances and endpoints, its budgets, I1/I2/I5 — except that there is no write ceiling: the
//! manifest of an approved script is definer rights, and nothing narrower than it is in play.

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
