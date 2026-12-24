//! Integration tests for `script::run_script` against the hermetic fixture upstream (see
//! `tests/fixture`). Mirrors `tests/runtime_budgets.rs`'s own pattern: `EndpointPlan`, the
//! `DispatchContext`/`ConcurrencyLimits`/`BudgetMeter` triple, and `loopback_pool()`/`service_for`
//! are all constructed by hand rather than through `resolve::build_plan` — this crate's script
//! layer is pure over those hand-built types and doesn't need a database to exercise — except
//! `state_tests`, which put a scratch Postgres behind the `state_*` host functions and skip
//! themselves when `TEST_DATABASE_URL` is unset.
//!
//! Plan/script builders live in `tests/script/support.rs`, split out purely to keep this file
//! under the workspace's 400-line cap (mirroring `tests/fixture/harness.rs`'s own reason for
//! existing next to `tests/fixture/mod.rs`).

mod common;
#[path = "script/dates_tests.rs"]
mod dates_tests;
mod fixture;
#[path = "script/json_yaml_tests.rs"]
mod json_yaml_tests;
#[path = "script/params_tests.rs"]
mod params_tests;
#[path = "script/regex_tests.rs"]
mod regex_tests;
#[path = "script/sandbox_tests.rs"]
mod sandbox_tests;
#[path = "script/state_tests.rs"]
mod state_tests;
#[path = "script/support.rs"]
mod support;

use std::time::Duration;

use switchyard::model::{Budgets, Param, ParamLocation, ParamType};
use switchyard::script::{RunScriptError, ScriptFailureKind};

use fixture::harness::slug;
use fixture::{Behavior, Fixture};
use support::{plan_with_script, run, script_def};

#[tokio::test]
async fn api_calls_the_declared_alias_and_returns_the_projected_value() {
    let f = Fixture::start().await;
    f.set("/items/1", Behavior::Json(serde_json::json!({"n": 1})));
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);
    let script = script_def(r#"api("items", "item", #{id: "1"}).await?"#);

    let value = run(&plan, Budgets::default(), &script_slug, &script)
        .await
        .expect("script succeeds");
    assert_eq!(value, serde_json::json!({"n": 1}));
}

#[tokio::test]
async fn api_returns_an_err_the_script_can_match_on_an_upstream_failure() {
    let f = Fixture::start().await;
    f.set("/items/1", Behavior::ExactBody { len: 5, byte: b'x' });
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);
    // `api()` returns a Rune `Result`; matching on it is the idiom a script uses to handle an
    // upstream failure itself — this is not a budget/termination case.
    let script = script_def(
        r#"
        match api("items", "item", #{id: "1"}).await {
            Ok(v) => v,
            Err(e) => `caught ${e.kind}`,
        }
        "#,
    );

    let value = run(&plan, Budgets::default(), &script_slug, &script)
        .await
        .expect("caught, so the script still succeeds");
    assert_eq!(value, serde_json::json!("caught response_not_json"));
}

#[tokio::test]
async fn api_many_results_land_in_input_order_under_reversed_completion_order() {
    let f = Fixture::start().await;
    // Item 0 answers slowest, item 4 answers fastest — completion order is the exact reverse of
    // input order, and the assembled array must still read 0..5 by input index.
    for i in 0..5u32 {
        let delay = Duration::from_millis(((5 - i) * 15) as u64);
        f.set(
            &format!("/items/{i}"),
            Behavior::SlowlorisTrickle {
                chunk_bytes: serde_json::to_vec(&serde_json::json!({"n": i})).unwrap(),
                delay,
                chunks: 1,
            },
        );
    }
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);
    let script = script_def(
        r#"
        let ids = [];
        for i in 0..5 { ids.push(#{id: `${i}`}); }
        api_many("items", "item", ids).await?
        "#,
    );

    let value = run(&plan, Budgets::default(), &script_slug, &script)
        .await
        .expect("script succeeds");
    let entries = value.as_array().expect("array result");
    assert_eq!(entries.len(), 5);
    for (i, entry) in entries.iter().enumerate() {
        assert_eq!(entry["index"], serde_json::json!(i));
        assert_eq!(entry["ok"], serde_json::json!(true));
        assert_eq!(entry["value"], serde_json::json!({"n": i}));
    }
}

#[tokio::test]
async fn api_many_partial_failure_yields_exactly_batch_len_entries_with_correct_indices() {
    let f = Fixture::start().await;
    for i in 0..4u32 {
        if i == 2 {
            f.set(
                &format!("/items/{i}"),
                Behavior::ExactBody { len: 5, byte: b'x' },
            );
        } else {
            f.set(
                &format!("/items/{i}"),
                Behavior::Json(serde_json::json!({"n": i})),
            );
        }
    }
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);
    let script = script_def(
        r#"
        let ids = [];
        for i in 0..4 { ids.push(#{id: `${i}`}); }
        api_many("items", "item", ids).await?
        "#,
    );

    let value = run(&plan, Budgets::default(), &script_slug, &script)
        .await
        .expect("api_many never fails for a per-item failure");
    let entries = value.as_array().expect("array result");
    assert_eq!(entries.len(), 4, "exactly batch.len() entries, never fewer");

    for (i, entry) in entries.iter().enumerate() {
        assert_eq!(entry["index"], serde_json::json!(i));
        if i == 2 {
            assert_eq!(entry["ok"], serde_json::json!(false));
            assert!(entry.get("value").is_none(), "value absent when !ok");
            // The error is an object carrying a stable `kind` a script can branch on, not a
            // message — branching on prose is not something a script author should have to do.
            assert!(entry["error"]["kind"].is_string(), "error.kind present");
            assert!(
                entry["error"]["message"].is_string(),
                "error.message present"
            );
        } else {
            assert_eq!(entry["ok"], serde_json::json!(true));
            assert!(entry.get("error").is_none(), "error absent when ok");
            assert_eq!(entry["value"], serde_json::json!({"n": i}));
        }
    }
}

#[tokio::test]
async fn api_try_matches_the_api_many_element_shape_for_a_single_call() {
    let f = Fixture::start().await;
    f.set("/items/9", Behavior::ExactBody { len: 5, byte: b'x' });
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);
    let script = script_def(r#"api_try("items", "item", #{id: "9"}).await?"#);

    let value = run(&plan, Budgets::default(), &script_slug, &script)
        .await
        .expect("api_try never fails");
    assert_eq!(value["ok"], serde_json::json!(false));
    assert_eq!(value["index"], serde_json::json!(0));
    assert!(value["error"]["kind"].is_string(), "error.kind present");
    assert!(
        value["error"]["message"].is_string(),
        "error.message present"
    );
}

#[tokio::test]
async fn reading_value_on_a_failed_entry_is_an_error_forcing_an_ok_check() {
    let f = Fixture::start().await;
    f.set("/items/1", Behavior::ExactBody { len: 5, byte: b'x' });
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);
    // Reading `.value` on a failed `api_try` entry must itself error — a missing object field is
    // a VM error in Rune, and "value absent iff !ok" together force the author to check `ok`.
    let script = script_def(r#"let r = api_try("items", "item", #{id: "1"}).await?; r.value"#);

    let err = run(&plan, Budgets::default(), &script_slug, &script)
        .await
        .expect_err("reading .value on a failed entry must error");
    match err {
        RunScriptError::Script(f) => assert_eq!(f.kind, ScriptFailureKind::Runtime),
        other => panic!("expected a script failure, got {other:?}"),
    }
}

#[tokio::test]
async fn an_undeclared_name_is_refused_i1() {
    let f = Fixture::start().await;
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);
    let script = script_def(r#"api("items", "not-declared", #{}).await?"#);

    let err = run(&plan, Budgets::default(), &script_slug, &script)
        .await
        .expect_err("an undeclared name must never reach HTTP");
    match err {
        RunScriptError::Script(f) => {
            assert_eq!(f.kind, ScriptFailureKind::Runtime);
            assert!(f.message.contains("not declared"), "{}", f.message);
        }
        other => panic!("expected a script failure, got {other:?}"),
    }
    assert!(
        f.seen().is_empty(),
        "an undeclared name must never dispatch"
    );
}

#[tokio::test]
async fn a_batch_over_the_static_cap_is_refused_without_attempting_any_call() {
    let f = Fixture::start().await;
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);
    let script = script_def(
        r#"
        let ids = [];
        for i in 0..501 { ids.push(#{id: `${i}`}); }
        api_many("items", "item", ids).await?
        "#,
    );

    let err = run(&plan, Budgets::default(), &script_slug, &script)
        .await
        .expect_err("a batch over the static cap is a script-authoring bug");
    match err {
        RunScriptError::Script(f) => assert_eq!(f.kind, ScriptFailureKind::Runtime),
        other => panic!("expected a script failure, got {other:?}"),
    }
    assert!(
        f.seen().is_empty(),
        "an oversized batch must never dispatch"
    );
}

#[tokio::test]
async fn modules_eval_and_timestamp_are_refused() {
    let f = Fixture::start().await;
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);

    for source in [r#"eval("1")"#, "mod secrets;\n1", "timestamp()"] {
        let err = run(&plan, Budgets::default(), &script_slug, &script_def(source))
            .await
            .expect_err(&format!("{source:?} must be refused"));
        assert!(matches!(err, RunScriptError::Script(_)), "{source:?}");
    }
}

#[tokio::test]
async fn a_runaway_loop_terminates_on_the_instruction_budget() {
    let f = Fixture::start().await;
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);
    let budgets = Budgets {
        wall_clock: Some(Duration::from_millis(50)),
        ..Budgets::default()
    };
    // A loop that never awaits cannot be preempted by the wall-clock watchdog; the instruction
    // budget is what stops it.
    let script = script_def(r#"let i = 0; loop { i += 1; }"#);

    let err = run(&plan, budgets, &script_slug, &script)
        .await
        .expect_err("the instruction budget must terminate the run");
    match err {
        RunScriptError::Script(failure) => {
            assert_eq!(failure.kind, ScriptFailureKind::Terminated);
        }
        other => panic!("expected a script failure, got {other:?}"),
    }
}

#[tokio::test]
async fn the_wall_clock_terminates_a_script_that_keeps_calling_the_host() {
    let f = Fixture::start().await;
    f.set("/items/1", Behavior::Json(serde_json::json!({"n": 1})));
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);
    let budgets = Budgets {
        wall_clock: Some(Duration::from_millis(100)),
        ..Budgets::default()
    };
    // Every iteration awaits the host; once the deadline passes, the bridge answers
    // `Terminated` and matching on the result does not help.
    let script =
        script_def(r#"loop { match api_try("items", "item", #{id: "1"}).await { _ => () } }"#);

    let err = run(&plan, budgets, &script_slug, &script)
        .await
        .expect_err("the wall clock must terminate the run");
    match err {
        RunScriptError::Script(failure) => {
            assert_eq!(failure.kind, ScriptFailureKind::Terminated);
            assert!(
                failure.message.contains("wall_clock"),
                "{}",
                failure.message
            );
        }
        other => panic!("expected a script failure, got {other:?}"),
    }
}

#[tokio::test]
async fn a_syntax_error_reports_the_correct_line_and_column() {
    let f = Fixture::start().await;
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);
    let script = script_def("let x = 1;\nlet y = ;\n");

    let err = run(&plan, Budgets::default(), &script_slug, &script)
        .await
        .expect_err("malformed source must not compile");
    match err {
        RunScriptError::Script(failure) => {
            assert_eq!(failure.kind, ScriptFailureKind::Compile);
            assert_eq!(failure.line, Some(2));
            assert!(failure.snippet.is_some());
        }
        other => panic!("expected a script failure, got {other:?}"),
    }
}

#[tokio::test]
async fn a_runtime_error_reports_the_line_of_the_offending_call() {
    let f = Fixture::start().await;
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);
    let script = script_def("let x = 1;\napi(\"items\", \"not-declared\", #{}).await.unwrap();\n");

    let err = run(&plan, Budgets::default(), &script_slug, &script)
        .await
        .expect_err("undeclared name must error");
    match err {
        RunScriptError::Script(failure) => {
            assert_eq!(failure.kind, ScriptFailureKind::Runtime);
            assert_eq!(failure.line, Some(2));
        }
        other => panic!("expected a script failure, got {other:?}"),
    }
}

#[tokio::test]
async fn caller_side_argument_mismatch_is_distinct_from_a_script_failure() {
    let f = Fixture::start().await;
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);
    let mut script = script_def("1");
    script.params = vec![Param {
        name: "required_arg".to_owned(),
        location: ParamLocation::Local,
        ty: ParamType::String,
        required: true,
        default: None,
        fixed: None,
        enum_values: None,
        description: None,
        position: 0,
    }];

    let err = run(&plan, Budgets::default(), &script_slug, &script)
        .await
        .expect_err("a missing required param must be refused before the script even runs");
    assert!(matches!(err, RunScriptError::Args(_)));
}
