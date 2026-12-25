//! The text values of the `runs` enum columns, both directions — one place, shared by the store
//! and every view that prints them.

use super::StoreError;
use super::run_types::{RunCallerKind, RunChannel, RunOutcome, RunState, RunTargetKind};

macro_rules! codec {
    ($ty:ty, $column:literal, $to:ident, $from:ident, [$($variant:ident => $text:literal),+ $(,)?]) => {
        pub fn $to(v: $ty) -> &'static str {
            match v {
                $(<$ty>::$variant => $text,)+
            }
        }

        pub fn $from(s: &str) -> Result<$ty, StoreError> {
            match s {
                $($text => Ok(<$ty>::$variant),)+
                other => Err(StoreError::Malformed(format!(
                    concat!($column, ": unrecognised value {:?}"),
                    other
                ))),
            }
        }
    };
}

codec!(RunTargetKind, "runs.target_kind", target_kind_to_str, str_to_target_kind, [
    ApiCall => "api_call",
    Script => "script",
    Endpoint => "endpoint",
    Command => "command",
    Agent => "agent",
]);

codec!(RunCallerKind, "runs.caller_kind", caller_kind_to_str, str_to_caller_kind, [
    Session => "session",
    Oauth => "oauth",
    IdpToken => "idp_token",
    ServiceToken => "service_token",
    Cli => "cli",
    Hook => "hook",
    Schedule => "schedule",
    RunToken => "run_token",
]);

codec!(RunOutcome, "runs.outcome", outcome_to_str, str_to_outcome, [
    Ok => "ok",
    Partial => "partial",
    Error => "error",
    Denied => "denied",
    BudgetExceeded => "budget_exceeded",
    Timeout => "timeout",
]);

codec!(RunState, "runs.status", state_to_str, str_to_state, [
    Queued => "queued",
    Dispatched => "dispatched",
    Running => "running",
    Succeeded => "succeeded",
    Failed => "failed",
    TimedOut => "timed_out",
    Cancelled => "cancelled",
    Interrupted => "interrupted",
    Expired => "expired",
]);

codec!(RunChannel, "runs.channel", channel_to_str, str_to_channel, [
    Mcp => "mcp",
    Http => "http",
    Test => "test",
    Cli => "cli",
    Nested => "nested",
    Script => "script",
    Hook => "hook",
    Schedule => "schedule",
]);

impl RunState {
    /// The lifecycle value named `s`, if any.
    pub fn parse(s: &str) -> Option<Self> {
        str_to_state(s).ok()
    }
}

impl RunOutcome {
    /// The outcome named `s`, if any.
    pub fn parse(s: &str) -> Option<Self> {
        str_to_outcome(s).ok()
    }
}

impl super::run_types::NewRun {
    /// A run through endpoint `endpoint` with every other field at a neutral value — for tests
    /// that write runs directly.
    #[doc(hidden)]
    pub fn for_tests(
        scope: crate::model::Scope,
        initiator: Option<uuid::Uuid>,
        endpoint: &str,
    ) -> Self {
        let slug = |s: &str| s.parse::<crate::model::Slug>().expect("valid test slug");
        Self {
            scope,
            initiator_user_id: initiator,
            initiator_token_id: None,
            endpoint_slug: Some(slug(endpoint)),
            tool_name: "thing".to_owned(),
            target_kind: RunTargetKind::ApiCall,
            target_slug: slug("thing"),
            caller_kind: RunCallerKind::Oauth,
            caller_id: initiator.unwrap_or_default().to_string(),
            delegation: None,
            delegation_subject: None,
            request_id: uuid::Uuid::new_v4().to_string(),
            execution_start: chrono::Utc::now(),
            definition_snapshot: serde_json::json!({}),
            definition_digest: "deadbeef".to_owned(),
            input_redacted: serde_json::json!({}),
            draft: false,
            versions: serde_json::json!({}),
            state_layer: None,
            parent_run_id: None,
            channel: RunChannel::Mcp,
            review_lineage: Vec::new(),
            deadline_at: chrono::Utc::now(),
            trigger_event_id: None,
            queued: false,
            agent_slug: None,
        }
    }
}

impl super::run_types::RunFinish {
    /// A finished run with `outcome` and no output — for tests.
    #[doc(hidden)]
    pub fn for_tests(outcome: RunOutcome) -> Self {
        Self {
            status: RunState::of_outcome(outcome),
            outcome: Some(outcome),
            output_redacted: None,
            errors: None,
            calls_made: 0,
            bytes_in: 0,
            pages_fetched: 0,
            budget_snapshot: None,
            timings: None,
            exec: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_state_round_trips() {
        for s in [
            RunState::Queued,
            RunState::Dispatched,
            RunState::Running,
            RunState::Succeeded,
            RunState::Failed,
            RunState::TimedOut,
            RunState::Cancelled,
            RunState::Interrupted,
            RunState::Expired,
        ] {
            assert_eq!(str_to_state(state_to_str(s)).unwrap(), s);
        }
        assert!(str_to_state("ok").is_err());
    }

    #[test]
    fn outcome_maps_onto_the_lifecycle() {
        assert_eq!(RunState::of_outcome(RunOutcome::Ok), RunState::Succeeded);
        assert_eq!(
            RunState::of_outcome(RunOutcome::Partial),
            RunState::Succeeded
        );
        assert_eq!(RunState::of_outcome(RunOutcome::Error), RunState::Failed);
        assert_eq!(RunState::of_outcome(RunOutcome::Denied), RunState::Failed);
        assert_eq!(
            RunState::of_outcome(RunOutcome::BudgetExceeded),
            RunState::Failed
        );
        assert_eq!(
            RunState::of_outcome(RunOutcome::Timeout),
            RunState::TimedOut
        );
        assert!(!RunState::Running.is_terminal() && RunState::Cancelled.is_terminal());
    }
}
