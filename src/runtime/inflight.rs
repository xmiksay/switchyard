//! Upstream calls handed to `run_batch` whose outcome is not in the run's audit sink yet. A run
//! stopped by cancel or the watchdog drops its body mid-batch, outcome and all; what is still in
//! flight then becomes a `run_calls` row anyway (error `cancelled` / `timeout`, no status), so a
//! request the upstream may already have seen is never missing from the audit trail.
//!
//! Callers mark a batch with [`InFlight::begin`] right before `run_batch` and clear it with
//! [`InFlight::end`] in the same synchronous step that moves the outcome into the audit sink —
//! never in a `Drop`, which would also fire for the dropped body.

use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::http::redact_url;
use crate::model::Slug;
use crate::resolve::plan::{PlannedApiCall, PlannedInstance};
use crate::store::NewRunCall;

/// What a `run_calls` row of a call with no outcome can say: the method and where it went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InFlightCall {
    instance_slug: Slug,
    auth: String,
    api_call_slug: Slug,
    service_slug: Slug,
    method: http::Method,
    /// The service's base URL and the method's path template — never the substituted arguments.
    url_redacted: String,
}

impl InFlightCall {
    pub fn of(instance: &PlannedInstance, planned: &PlannedApiCall) -> Self {
        Self {
            instance_slug: instance.slug.clone(),
            auth: instance.auth.label(),
            api_call_slug: planned.api_call.slug.clone(),
            service_slug: planned.service.slug.clone(),
            method: planned.api_call.method.clone(),
            url_redacted: format!(
                "{}{}",
                redact_url(&planned.service.base_url).trim_end_matches('/'),
                planned.api_call.path_template
            ),
        }
    }
}

/// One run's in-flight batches, keyed in the order they began.
#[derive(Debug, Default)]
pub struct InFlight {
    batches: Mutex<(u64, BTreeMap<u64, Vec<InFlightCall>>)>,
}

impl InFlight {
    /// Marks `calls` as about to be sent; the key clears them.
    pub fn begin(&self, calls: Vec<InFlightCall>) -> u64 {
        match self.batches.lock() {
            Ok(mut b) => {
                let key = b.0;
                b.0 += 1;
                b.1.insert(key, calls);
                key
            }
            Err(_) => u64::MAX,
        }
    }

    /// The batch `key` has its outcome in the audit sink.
    pub fn end(&self, key: u64) {
        if let Ok(mut b) = self.batches.lock() {
            b.1.remove(&key);
        }
    }

    /// Everything still in flight, in the order it began.
    pub fn take(&self) -> Vec<InFlightCall> {
        match self.batches.lock() {
            Ok(mut b) => std::mem::take(&mut b.1).into_values().flatten().collect(),
            Err(_) => Vec::new(),
        }
    }
}

/// `run_calls` rows for calls a stopped run left in flight, numbered from `first_seq`.
pub fn rows(calls: &[InFlightCall], first_seq: usize, error: &str) -> Vec<NewRunCall> {
    calls
        .iter()
        .enumerate()
        .map(|(i, c)| NewRunCall {
            seq: i32::try_from(first_seq + i).unwrap_or(i32::MAX),
            instance_slug: Some(c.instance_slug.clone()),
            auth: Some(c.auth.clone()),
            api_call_slug: c.api_call_slug.clone(),
            service_slug: c.service_slug.clone(),
            method: c.method.clone(),
            url_redacted: c.url_redacted.clone(),
            headers_redacted: None,
            body_redacted: None,
            status_code: None,
            response_bytes: None,
            response_truncated: false,
            error: Some(format!(
                "{error}: the run stopped before this call's outcome was known"
            )),
            timings: None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(slug: &str) -> InFlightCall {
        let s: Slug = slug.parse().expect("valid slug");
        InFlightCall {
            instance_slug: s.clone(),
            auth: "none".to_owned(),
            api_call_slug: s.clone(),
            service_slug: s,
            method: http::Method::GET,
            url_redacted: "https://api.example.com/items/{id}".to_owned(),
        }
    }

    #[test]
    fn an_ended_batch_leaves_nothing_and_the_rest_come_back_in_order() {
        let f = InFlight::default();
        let first = f.begin(vec![call("a")]);
        let done = f.begin(vec![call("b")]);
        f.begin(vec![call("c"), call("d")]);
        f.end(done);
        let left: Vec<String> = f
            .take()
            .iter()
            .map(|c| c.api_call_slug.as_str().to_owned())
            .collect();
        assert_eq!(left, ["a", "c", "d"]);
        assert!(f.take().is_empty(), "take drains");
        f.end(first);
    }

    #[test]
    fn rows_number_on_from_the_audit_and_name_the_stop() {
        let rows = rows(&[call("a"), call("b")], 3, "timeout");
        assert_eq!(rows.iter().map(|r| r.seq).collect::<Vec<_>>(), [3, 4]);
        assert!(rows.iter().all(|r| r.status_code.is_none()));
        assert!(
            rows[0]
                .error
                .as_deref()
                .is_some_and(|e| e.starts_with("timeout:"))
        );
    }
}
