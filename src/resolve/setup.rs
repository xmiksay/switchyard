//! The instances of a package's setup steps (roadmap Fáze 7, design §4.3), planned like a
//! command's `env_from`: of the package's scope, authorized as an application (`token` or `app`
//! — a `delegated` or `none` instance has no credential a process could receive), and, for a
//! `checkout`, bound to the URL's origin (I5: an editor cannot send the instance's token to
//! another host by changing the URL — the plan refuses it on every save, approval and run).

use std::collections::BTreeMap;

use crate::model::{Access, Scope, SetupStep, Slug};
use crate::store::{Conn, Stores};

use super::ResolveError;
use super::plan::{PlannedAuth, PlannedInstance};

/// Instance slug → planned instance, for every instance `steps` use. `invalid` builds the
/// package's own error.
pub(super) async fn plan_setup<C: Conn>(
    stores: &Stores<C>,
    scope: Scope,
    referrer: &'static str,
    steps: &[SetupStep],
    invalid: impl Fn(String) -> ResolveError,
) -> Result<BTreeMap<String, PlannedInstance>, ResolveError> {
    let mut out: BTreeMap<String, PlannedInstance> = BTreeMap::new();
    for (i, step) in steps.iter().enumerate() {
        for name in step.instances() {
            let slug: Slug = name
                .parse()
                .map_err(|_| invalid(format!("setup[{i}]: {name:?} is not an instance slug")))?;
            let planned = match out.get(name) {
                Some(p) => p.clone(),
                None => super::instance_bind::plan_instance(
                    stores,
                    scope,
                    referrer,
                    &slug,
                    Access::Read,
                )
                .await?
                .ok_or_else(|| invalid(format!("setup[{i}]: instance {name:?} is broken")))?,
            };
            if !matches!(
                planned.auth,
                PlannedAuth::Token { .. } | PlannedAuth::App { .. }
            ) {
                return Err(invalid(format!(
                    "setup[{i}]: instance {name:?} must use a `token` or `app` authorization \
                     (a `{}` one has no credential a process could receive)",
                    planned.auth.label()
                )));
            }
            // A URL template's placeholders sit only in its path (`setup::url_template`), so the
            // origin parsed here is the one every filled-in URL has.
            if let SetupStep::Checkout(c) = step {
                let origin = url::Url::parse(&c.url)
                    .ok()
                    .map(|u| u.origin().ascii_serialization());
                if origin.as_deref() != Some(planned.origin.ascii_serialization().as_str()) {
                    return Err(invalid(format!(
                        "setup[{i}]: checkout url {:?} is not on instance {name:?}'s origin {} (I5)",
                        c.url,
                        planned.origin.ascii_serialization()
                    )));
                }
            }
            out.insert(name.to_owned(), planned);
        }
    }
    Ok(out)
}
