//! `agent_result`'s tests, split off for the 400-line cap.

use super::*;

fn done(report: AgentReport) -> Finished {
    Finished {
        exit_code: Some(0),
        agent: Some(report),
        ..Finished::default()
    }
}

fn ok() -> AgentReport {
    AgentReport {
        subtype: Some("success".into()),
        structured_output: Some(json!({"verdict": "approve", "tok": "sk-1"})),
        total_cost_usd: Some(0.5),
        ..AgentReport::default()
    }
}

#[test]
fn a_conforming_result_is_the_value_and_secrets_are_masked() {
    let schema = json!({"type": "object", "required": ["verdict"]});
    let (b, cost) = finished(&done(ok()), &schema, &[b"sk-1".to_vec()], 1000);
    assert_eq!(b.outcome, RunOutcome::Ok);
    assert_eq!(b.value, Some(json!({"verdict": "approve", "tok": "***"})));
    assert_eq!(cost, Some(0.5));
    assert_eq!(b.exec.unwrap()["cost_usd"], json!(0.5));
}

#[test]
fn every_failure_has_its_kind() {
    let schema = json!({"type": "object", "required": ["missing"]});
    let kind = |f: Finished| {
        let (b, _) = finished(&f, &schema, &[], 1000);
        (
            b.outcome,
            b.exec.unwrap()["error_kind"]
                .as_str()
                .unwrap_or("")
                .to_owned(),
        )
    };
    assert_eq!(kind(done(ok())).1, "output_schema_violation");
    let mut r = ok();
    r.subtype = Some("error_max_budget_usd".into());
    r.is_error = true;
    assert_eq!(
        kind(done(r)),
        (RunOutcome::BudgetExceeded, "budget_exceeded".into())
    );
    let mut f = done(AgentReport::default());
    f.exit_code = Some(1);
    assert_eq!(kind(f).1, "agent_failed");
    let mut f = done(ok());
    f.timed_out = true;
    assert_eq!(kind(f), (RunOutcome::Timeout, "timeout".into()));
    let r = AgentReport {
        not_logged_in: true,
        ..AgentReport::default()
    };
    assert_eq!(kind(done(r)).1, "runner_not_logged_in");
    let mut r = ok();
    r.mcp_failed = vec!["sy-cmds".into()];
    assert_eq!(kind(done(r)).1, "mcp_unavailable");
    assert_eq!(kind(Finished::default()).1, "agent_failed");
}

#[test]
fn a_session_ends_by_idle_exit_crash_budget_or_timeout() {
    let end = |f: Finished| {
        let (b, by) = session_finished(&f, &[], 1000);
        (b.outcome, by)
    };
    let idle = AgentReport {
        idle_closed: true,
        ..AgentReport::default()
    };
    assert_eq!(end(done(idle.clone())), (RunOutcome::Ok, "idle"));
    assert_eq!(
        end(done(AgentReport::default())),
        (RunOutcome::Ok, "exited")
    );
    let mut crash = done(AgentReport::default());
    crash.exit_code = Some(1);
    assert_eq!(end(crash), (RunOutcome::Error, "crash"));
    let mut slow = done(idle);
    slow.timed_out = true;
    assert_eq!(end(slow), (RunOutcome::Timeout, "timeout"));
    let budget = AgentReport {
        subtype: Some("error_max_budget_usd".into()),
        ..AgentReport::default()
    };
    assert_eq!(end(done(budget)), (RunOutcome::BudgetExceeded, "budget"));
    assert_eq!(end(Finished::default()).1, "crash");
}

#[test]
fn a_short_secret_never_turns_a_success_into_a_failure_and_names_are_stored_masked() {
    let schema = json!({});
    let secrets = [b"ess".to_vec(), b"y-".to_vec(), b"LONG-SECRET".to_vec()];
    let (b, _) = finished(&done(ok()), &schema, &secrets, 1000);
    assert_eq!(b.outcome, RunOutcome::Ok, "{:?}", b.error);
    let exec = b.exec.unwrap();
    assert_eq!(exec["agent"]["subtype"], json!(output::CONTAINS_SECRET));
    let mut r = ok();
    r.mcp_failed = vec!["sy-cmds".into()];
    let (b, _) = finished(&done(r), &schema, &secrets, 1000);
    let exec = b.exec.unwrap();
    assert_eq!(exec["error_kind"], json!("mcp_unavailable"));
    assert_eq!(
        exec["agent"]["mcp_failed"],
        json!([output::CONTAINS_SECRET])
    );
    assert!(!b.error.unwrap().contains("y-"));
    let mut r = ok();
    r.subtype = Some("error_LONG-SECRET".into());
    let (b, _) = finished(&done(r.clone()), &schema, &secrets, 1000);
    assert_eq!(
        b.error.as_deref(),
        Some(r#"agent_failed: the CLI reported Some("error_***")"#)
    );
    let (b, by) = session_finished(&done(r), &secrets, 1000);
    assert_eq!(by, "exited");
    assert_eq!(b.exec.unwrap()["agent"]["subtype"], json!("error_***"));
}

#[test]
fn a_secret_in_a_number_of_the_structured_output_is_refused() {
    let schema = json!({});
    for (so, secret) in [
        (r#"{"x": 912345678}"#, "12345678"),
        (
            r#"{"n": 12345678901234567890123}"#,
            "12345678901234567890123",
        ),
        (r#"{"x": 1.50}"#, "1.50"),
    ] {
        // What a runner that did not withhold it sends, as the server parses the frame.
        let mut r = ok();
        r.structured_output = Some(serde_json::from_str(so).unwrap());
        let (b, _) = finished(&done(r), &schema, &[secret.as_bytes().to_vec()], 1000);
        assert_eq!(b.value, None, "{so}");
        let exec = b.exec.unwrap();
        assert_eq!(exec["error_kind"], json!("output_schema_violation"));
        assert_eq!(exec.get("result_raw"), None);
        assert!(!b.error.unwrap().contains(secret));
    }
}
