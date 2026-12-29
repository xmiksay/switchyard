//! [`dispatch`] is **the only path in the crate that can reach
//! `http::send`** (via `http::paginate`, which calls it). Every other way of getting from a name
//! to an HTTP request — a script's `api()`/`api_many()`/`api_try()`, a directly-invoked tool, the
//! CLI — must funnel through this function.
//!
//! Name resolution has two shapes ([`CallName`]):
//! - a script's `api(instance, method, ..)` ([`CallName::Method`], `caller_script = Some`): the
//!   instance must be in the script's manifest (`plan.script_instances`) and the method one the
//!   plan planned for that instance under this endpoint's write ceiling — I1's data structure;
//!   a name outside it never reaches HTTP. A script declared `read` reaches only `read` methods
//!   (issue #52). A manifest instance whose service was deleted is
//!   `service_deleted`, whatever the method.
//! - a directly-invoked tool ([`CallName::Tool`], `caller_script = None`), resolved against the
//!   plan's own tools (aliases applied). A script tool cannot be dispatched directly — running a
//!   script is [`crate::script::run_script`]'s job.
//!
//! Before sending, the instance's authorization becomes a ready header
//! (`runtime::credentials`), minted once per call — never per redirect hop.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use serde_json::Value;

use crate::http::{CallResponse, SendParams, SsrfPolicy, UpstreamPool};
use crate::model::{Access, Slug};
use crate::project::CompiledProjection;
use crate::resolve::EndpointPlan;
use crate::resolve::plan::{PlannedApiCall, PlannedInstance, ToolTarget};
use crate::schema::{bind_args, omit_null_optionals};

use super::credentials::RunCredentials;

mod error;
pub use error::{DispatchAttempt, DispatchError};

/// What a call names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallName {
    /// A tool of the endpoint (a direct MCP/CLI/test call).
    Tool(String),
    /// `api(instance, method, ..)` from a script.
    Method { instance: String, method: String },
}

impl fmt::Display for CallName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CallName::Tool(name) => f.write_str(name),
            CallName::Method { instance, method } => write!(f, "{instance}.{method}"),
        }
    }
}

/// Static context shared by every dispatch in a run — built once, reused across every call in
/// every batch.
pub struct DispatchContext<'a> {
    pub pool: &'a UpstreamPool,
    pub policy: &'a SsrfPolicy,
    pub credentials: &'a RunCredentials,
    pub max_redirects: u8,
}

/// The per-call knobs that come from `runtime::budget::BudgetMeter` and are — per the plan —
/// computed **once per batch** and shared by every call the batch dispatches, never recomputed
/// per call: that's what makes a byte/page/time race between concurrent calls impossible instead
/// of merely unlikely.
#[derive(Debug, Clone, Copy)]
pub struct CallBudget {
    pub max_response_bytes: u64,
    pub max_pages: u32,
    pub deadline: Duration,
}

/// One dispatched call's result: every page `http::paginate` fetched (in fetch order — pagination
/// is inherently sequential, so this is already deterministic without any fan-out machinery), and
/// the value the caller sees after projection.
#[derive(Debug, Clone)]
pub struct DispatchOutcome {
    pub instance_slug: Slug,
    /// The authorization kind the call went out with (`runs_calls.auth`).
    pub auth: String,
    pub api_call_slug: Slug,
    pub service_slug: Slug,
    pub method: ::http::Method,
    /// The first (only, for a non-paginated call) request's headers/body as bound by
    /// `http::bind` — credential-free by construction: `bind` never sees a credential, only
    /// `http::send` attaches the minted header, later and separately. Safe for `runtime::recorder` to redact and
    /// persist verbatim as the audit trail of what was actually sent.
    pub request_headers: BTreeMap<String, String>,
    pub request_body: Option<Value>,
    pub pages: Vec<CallResponse>,
    pub value: Value,
}

impl DispatchOutcome {
    /// Total response bytes across every page, counted **after decompression, before
    /// projection** — the plan's own wording for what a byte budget measures.
    pub fn bytes_in(&self) -> u64 {
        self.pages.iter().map(|p| p.body.len() as u64).sum()
    }

    pub fn pages_fetched(&self) -> u32 {
        self.pages.len() as u32
    }
}

/// Resolves `name` to the instance and method it names, per the module docs, and — in a draft
/// run — refuses what the draft may not call (roadmap 2c). Pure (no I/O).
pub fn resolve<'a>(
    plan: &'a EndpointPlan,
    caller_script: Option<&Slug>,
    name: &CallName,
) -> Result<(&'a PlannedInstance, &'a PlannedApiCall), DispatchError> {
    let (instance, planned) = resolve_name(plan, caller_script, name)?;
    check_draft(plan, instance, planned)?;
    Ok((instance, planned))
}

/// A draft never uses an unapproved instance on an application authorization (unless its author
/// may approve), never a pending authorization, and calls an approved space instance only as
/// its author could (§4/B1) — all decided before any token is minted.
fn check_draft(
    plan: &EndpointPlan,
    instance: &PlannedInstance,
    planned: &PlannedApiCall,
) -> Result<(), DispatchError> {
    use crate::resolve::draft::DraftInstance;
    let Some(draft) = &plan.draft else {
        return Ok(());
    };
    match draft.instances.get(&instance.slug) {
        Some(DraftInstance::Refused(reason)) => Err(DispatchError::UnapprovedInstance {
            instance: instance.slug.as_str().to_owned(),
            reason: *reason,
        }),
        Some(DraftInstance::Approved { max_access }) => {
            if max_access.is_some_and(|max| planned.api_call.access <= max) {
                Ok(())
            } else {
                Err(DispatchError::DraftCallDenied {
                    instance: instance.slug.as_str().to_owned(),
                    method: planned.api_call.slug.as_str().to_owned(),
                })
            }
        }
        Some(DraftInstance::Unapproved) => Ok(()),
        // Every planned instance is classified; an unclassified one is refused, not trusted.
        None => Err(DispatchError::UnapprovedInstance {
            instance: instance.slug.as_str().to_owned(),
            reason: crate::resolve::draft::DraftRefusal::UnapprovedAuthorization,
        }),
    }
}

fn resolve_name<'a>(
    plan: &'a EndpointPlan,
    caller_script: Option<&Slug>,
    name: &CallName,
) -> Result<(&'a PlannedInstance, &'a PlannedApiCall), DispatchError> {
    let not_declared = || DispatchError::NotDeclared {
        name: name.to_string(),
    };
    match (caller_script, name) {
        (Some(script), CallName::Method { instance, method }) => {
            let instance: Slug = instance.parse().map_err(|_| not_declared())?;
            let method: Slug = method.parse().map_err(|_| not_declared())?;
            let manifest = plan.script_instances.get(script).ok_or_else(not_declared)?;
            if !manifest.contains(&instance) {
                return Err(not_declared());
            }
            if plan.broken_instances.contains(&instance) {
                return Err(DispatchError::ServiceDeleted {
                    instance: instance.as_str().to_owned(),
                });
            }
            let found = plan.method(&instance, &method).ok_or_else(not_declared)?;
            if found.1.api_call.access == Access::Write && plan.script_reads_only(script) {
                return Err(DispatchError::AboveDeclaredAccess {
                    name: name.to_string(),
                });
            }
            Ok(found)
        }
        (None, CallName::Tool(tool)) => {
            let tool = plan.tool(tool).ok_or_else(not_declared)?;
            match &tool.target {
                ToolTarget::Method { instance, method } => {
                    plan.method(instance, method).ok_or_else(not_declared)
                }
                ToolTarget::Script(_)
                | ToolTarget::Nested { .. }
                | ToolTarget::Command(_)
                | ToolTarget::Agent(_) => Err(DispatchError::NotAnApiCall {
                    name: name.to_string(),
                }),
            }
        }
        _ => Err(not_declared()),
    }
}

/// Resolves, binds, sends and projects one call. See the module docs for what makes this the
/// crate's sole route to `http::send`, and [`CallBudget`] for why its fields are computed once
/// per batch rather than passed fresh per call.
pub async fn dispatch(
    plan: &EndpointPlan,
    ctx: &DispatchContext<'_>,
    caller_script: Option<&Slug>,
    name: &CallName,
    args: &Value,
    budget: CallBudget,
) -> Result<DispatchOutcome, DispatchError> {
    let (instance, planned) = resolve(plan, caller_script, name)?;
    let auth_label = instance.auth.label();

    // Only a script's args: an omitted optional script param is `()` in scope, so forwarding it
    // (or a field copied from an upstream response) must read as "omitted", not as a type error.
    // A direct MCP caller simply leaves the key out, and its `null` stays the error it always was.
    let args = match caller_script {
        Some(_) => Cow::Owned(omit_null_optionals(&planned.api_call.params, args)),
        None => Cow::Borrowed(args),
    };
    let bound_args = bind_args(&planned.api_call.params, &args)?;
    let request = crate::http::bind(&planned.api_call, &planned.service, &bound_args)?;
    let request_headers = request.headers.clone();
    let request_body = request.body.clone();

    let client =
        ctx.pool
            .client_for(&planned.service)
            .await
            .map_err(|e| DispatchError::Client {
                message: e.to_string(),
            })?;

    let auth = ctx
        .credentials
        .header_for(instance)
        .await
        .map_err(|error| DispatchError::Delegation { error })?;

    let static_cap = planned
        .api_call
        .max_response_bytes
        .unwrap_or(planned.service.max_response_bytes);
    let send_params = SendParams {
        allowlist: &planned.service.origin_allowlist,
        policy: ctx.policy,
        auth: auth.as_ref(),
        max_response_bytes: static_cap.min(budget.max_response_bytes),
        deadline: budget.deadline,
        max_redirects: ctx.max_redirects,
    };

    let pages = crate::http::paginate(
        &client,
        request,
        &planned.api_call.pagination,
        budget.max_pages,
        send_params,
    )
    .await?;

    // A non-2xx upstream response is a failure, not a value. Projecting an error body and
    // handing it back as a successful result is the worst outcome available: the model cannot
    // tell it apart from real data, and the projection will usually "succeed" on it — an error
    // payload is still JSON. This is the plan's `kind: "http_status"` per-item failure.
    //
    // From here on, `pages` is a real, completed upstream exchange — every remaining failure
    // path attaches it as a `DispatchAttempt` so `runtime::recorder` can still write a truthful
    // `run_calls` row even though the call as a whole didn't succeed (see `DispatchAttempt`'s own
    // doc for why that lives on the error rather than reshaping `ItemOutcome`).
    if let Some(bad) = pages.iter().find(|p| !p.status.is_success()) {
        let error = http_status_error(bad);
        // `bad` borrows `pages`; its borrow ends with the statement above, so `pages` can move.
        let attempt = DispatchAttempt {
            instance_slug: instance.slug.clone(),
            auth: auth_label.clone(),
            api_call_slug: planned.api_call.slug.clone(),
            service_slug: planned.service.slug.clone(),
            method: planned.api_call.method.clone(),
            request_headers,
            request_body,
            pages,
        };
        return Err(error.with_attempt(attempt));
    }
    let value = match project_pages(planned, &pages) {
        Ok(value) => value,
        Err(e) => {
            let attempt = DispatchAttempt {
                instance_slug: instance.slug.clone(),
                auth: auth_label.clone(),
                api_call_slug: planned.api_call.slug.clone(),
                service_slug: planned.service.slug.clone(),
                method: planned.api_call.method.clone(),
                request_headers,
                request_body,
                pages,
            };
            return Err(e.with_attempt(attempt));
        }
    };

    Ok(DispatchOutcome {
        instance_slug: instance.slug.clone(),
        auth: auth_label,
        api_call_slug: planned.api_call.slug.clone(),
        service_slug: planned.service.slug.clone(),
        method: planned.api_call.method.clone(),
        request_headers,
        request_body,
        pages,
        value,
    })
}

/// Builds the failure for a non-2xx page, carrying a bounded excerpt of the upstream's body.
/// Truncated because an upstream error page can be a megabyte of HTML, and redacted because it
/// is about to cross into a model's context and an audit row (I4).
fn http_status_error(page: &CallResponse) -> DispatchError {
    const DETAIL_CAP: usize = 512;
    let body = String::from_utf8_lossy(&page.body);
    let mut detail = crate::http::redact_message(body.trim());
    if detail.len() > DETAIL_CAP {
        // `truncate` panics off a char boundary, and the body is arbitrary upstream bytes.
        detail.truncate(detail.floor_char_boundary(DETAIL_CAP));
        detail.push('\u{2026}');
    }
    DispatchError::HttpStatus {
        status: page.status.as_u16(),
        reason: page.status.canonical_reason().unwrap_or("").to_owned(),
        detail,
        attempt: None,
    }
}

/// Applies the api_call's projection (if any) to each page's body independently and in fetch
/// order (I7 — pagination is already sequential, so this adds no reordering risk of its own),
/// then collapses to a single value for the common one-page case or an array of per-page values
/// otherwise.
///
/// Recompiles the projection from `planned.api_call.projection` (the raw, pre-compile
/// `model::Projection`) on every call rather than reusing `planned.projection`
/// (`resolve::plan::CompiledProjection`, already parsed once at plan-build time): that type's
/// fields are `pub`, but `crate::project::CompiledProjection` — the type `crate::project::apply`
/// actually takes — only exposes a private-field, `compile`-only constructor. This is a real
/// inefficiency (every dispatch re-parses every JSONPath expression in the projection instead of
/// reusing the copy already parsed at plan-build time); fixing it would need a `pub(crate)`
/// constructor (or field access) on `project::CompiledProjection` so this function could adapt
/// the already-parsed `resolve::plan::CompiledProjection` directly.
fn project_pages(planned: &PlannedApiCall, pages: &[CallResponse]) -> Result<Value, DispatchError> {
    let compiled = planned
        .api_call
        .projection
        .as_ref()
        .map(CompiledProjection::compile)
        .transpose()
        .map_err(|source| DispatchError::Projection {
            source,
            attempt: None,
        })?;

    let mut values = Vec::with_capacity(pages.len());
    for page in pages {
        let body: Value = if page.body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&page.body).map_err(|e| DispatchError::ResponseNotJson {
                message: e.to_string(),
                attempt: None,
            })?
        };
        let projected = match &compiled {
            Some(p) => {
                crate::project::apply(p, &body).map_err(|source| DispatchError::Projection {
                    source,
                    attempt: None,
                })?
            }
            None => body,
        };
        values.push(projected);
    }

    Ok(if values.len() == 1 {
        values.swap_remove(0)
    } else {
        Value::Array(values)
    })
}

#[cfg(test)]
#[path = "dispatch_tests.rs"]
mod tests;
