//! What explains a failed run in the Errors section's events list (#67): one `(kind, message)`
//! out of `runs.errors`, split from `errors_view` to keep it under the line cap.

use serde_json::Value;

/// The `(kind, message)` that explains a run. `runs.errors` is a per-item array
/// (`{index, name, error: {kind, message}}`) with run-level entries (`{kind, message}`, no
/// `index`: the body's own failure — a script's error, `output_schema_violation`, a job's
/// verdict — a cancel, the watchdog) appended, or one object (a lost runner). The last run-level
/// entry is why the run ended, whatever its status: an item error before it may be a call the
/// script tolerated (`api_try`). Only a run with no run-level entry falls back to its first item.
pub(super) fn first_error(errors: Option<&Value>) -> (Option<String>, Option<String>) {
    let first = match errors {
        Some(Value::Array(list)) => list
            .iter()
            .rev()
            .find(|e| e.get("index").is_none())
            .or_else(|| list.first()),
        Some(v @ Value::Object(_)) => Some(v),
        _ => None,
    };
    let Some(first) = first else {
        return (None, None);
    };
    let err = first
        .get("error")
        .filter(|e| e.is_object())
        .unwrap_or(first);
    let text = |k: &str| err.get(k).and_then(Value::as_str).map(str::to_owned);
    (text("kind"), text("message"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_runs_first_error_in_each_shape() {
        let item = json!([{"index": 0, "name": "a",
            "error": {"kind": "http_status", "message": "upstream 500", "status": 500}}]);
        assert_eq!(
            first_error(Some(&item)),
            (Some("http_status".into()), Some("upstream 500".into()))
        );
        let run_level = json!([{"kind": "missing_var", "message": "missing_var: X"}]);
        assert_eq!(
            first_error(Some(&run_level)),
            (Some("missing_var".into()), Some("missing_var: X".into()))
        );
        let object = json!({"kind": "runner_lost", "message": "gone"});
        assert_eq!(first_error(Some(&object)).0.as_deref(), Some("runner_lost"));
        let no_kind = json!([{"kind": null, "message": "exit 1"}]);
        assert_eq!(first_error(Some(&no_kind)), (None, Some("exit 1".into())));
        assert_eq!(first_error(None), (None, None));
        assert_eq!(first_error(Some(&json!([]))), (None, None));
    }

    #[test]
    fn a_run_level_entry_wins_over_a_tolerated_call_error() {
        let errors = json!([
            {"index": 0, "name": "a", "error": {"kind": "http_status", "message": "upstream 500"}},
            {"index": 1, "name": "b", "error": {"kind": "http_status", "message": "upstream 502"}},
            {"kind": "output_schema_violation", "message": "output_schema_violation: /x"}
        ]);
        assert_eq!(
            first_error(Some(&errors)),
            (
                Some("output_schema_violation".into()),
                Some("output_schema_violation: /x".into())
            )
        );
        let stopped = json!([
            {"index": 0, "name": "a", "error": {"kind": "http_status", "message": "upstream 500"}},
            {"kind": "timeout", "message": "the run passed its deadline"}
        ]);
        assert_eq!(first_error(Some(&stopped)).0.as_deref(), Some("timeout"));
        // No run-level entry: the first item's error still explains it.
        let items = json!([
            {"index": 0, "name": "a", "error": {"kind": "http_status"}},
            {"index": 1, "name": "b", "error": {"kind": "budget_exceeded"}}
        ]);
        assert_eq!(first_error(Some(&items)).0.as_deref(), Some("http_status"));
    }
}
