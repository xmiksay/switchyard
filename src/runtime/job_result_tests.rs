use serde_json::json;

use super::*;

fn cap(text: &str) -> Captured {
    let mut c = Captured::default();
    c.push(text.as_bytes(), usize::MAX);
    c
}

fn exited(code: i32, result: Option<&str>) -> Finished {
    Finished {
        exit_code: Some(code),
        stdout: cap("$ echo hi\nhi\n"),
        result: result.map(cap),
        ..Finished::default()
    }
}

#[test]
fn a_result_is_strict_json_checked_against_the_schema() {
    let schema = json!({"type": "object", "required": ["n"]});
    let b = command_finished(&exited(0, Some("{\"n\": 1}\n")), &schema, &[], 1000);
    assert_eq!(b.outcome, RunOutcome::Ok);
    assert_eq!(b.value, Some(json!({"n": 1})));
    let exec = b.exec.unwrap();
    assert_eq!(exec["stdout"], "$ echo hi\nhi\n");
    assert_eq!(exec["exit_code"], 0);

    for (raw, needle) in [
        (Some("ok"), "not valid JSON"),
        (Some("{\"m\": 1}"), "does not match"),
        (None, "does not match"),
    ] {
        let b = command_finished(&exited(0, raw), &schema, &[], 1000);
        assert_eq!(b.outcome, RunOutcome::Error);
        assert!(
            b.error.as_deref().unwrap().contains(needle),
            "{:?}",
            b.error
        );
        assert_eq!(b.exec.unwrap()["error_kind"], "output_schema_violation");
    }
    let b = command_finished(&exited(0, Some("\"x\"")), &json!({}), &[], 2);
    assert!(b.error.unwrap().contains("larger than"));
}

#[test]
fn an_empty_schema_and_no_file_is_null_and_a_failure_is_no_value() {
    let b = command_finished(&exited(0, None), &json!({}), &[], 1000);
    assert_eq!((b.outcome, b.value), (RunOutcome::Ok, Some(Value::Null)));
    let b = command_finished(&exited(3, Some("{}")), &json!({}), &[], 1000);
    assert_eq!(b.outcome, RunOutcome::Error);
    assert_eq!(b.value, None);
    assert_eq!(b.exec.unwrap()["error_kind"], "exit");
}

#[test]
fn secrets_are_masked_in_the_result() {
    let b = command_finished(
        &exited(0, Some("{\"t\": \"tok-12345\"}")),
        &json!({}),
        &[b"tok-12345".to_vec()],
        1000,
    );
    assert_eq!(b.value, Some(json!({"t": "***"})));
}

#[test]
fn a_failed_setup_names_its_step() {
    let out = ExecOutcome::SetupFailed {
        step: 1,
        message: "setup step 1 exited with Some(3)".into(),
        finished: Finished {
            exit_code: Some(3),
            ..Finished::default()
        },
    };
    let b = not_finished(out, &[], 100).unwrap_err();
    let exec = b.exec.unwrap();
    assert_eq!(exec["error_kind"], "setup_failed");
    assert_eq!(
        exec["setup"],
        json!({"step": 1, "exit_code": 3, "timed_out": false})
    );
}
