//! The sandbox acceptance test (roadmap Fáze 1): a script reaches no filesystem, network,
//! process or environment — the names do not even resolve — and a runaway allocation or loop is
//! stopped. The exhaustive name list is the golden probe in `src/script/engine_tests.rs`; this
//! is the same promise checked end to end through `run_script`.

use switchyard::model::Budgets;
use switchyard::script::{RunScriptError, ScriptFailureKind};

use super::support::{plan_with_script, run, script_def};
use crate::fixture::{Behavior, Fixture, harness::slug};

async fn failure(source: &str) -> (ScriptFailureKind, String) {
    let f = Fixture::start().await;
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);
    match run(&plan, Budgets::default(), &script_slug, &script_def(source)).await {
        Err(RunScriptError::Script(failure)) => (failure.kind, failure.message),
        other => panic!("{source:?} must fail, got {other:?}"),
    }
}

#[tokio::test]
async fn no_filesystem_network_process_or_environment() {
    for source in [
        r#"std::fs::read_to_string("/etc/passwd")"#,
        r#"std::fs::write("/tmp/x", "y")"#,
        r#"std::net::TcpStream::connect("127.0.0.1:22")"#,
        r#"std::process::Command::new("/bin/sh")"#,
        r#"std::env::var("DATABASE_URL")"#,
        r#"std::env::vars()"#,
        "mod secrets;\n1",
    ] {
        let (kind, _) = failure(source).await;
        assert_eq!(
            kind,
            ScriptFailureKind::Compile,
            "{source:?} must not compile"
        );
    }
}

#[tokio::test]
async fn a_runaway_allocation_is_stopped_by_the_memory_limit() {
    let (kind, message) = failure(r#"let s = "x"; loop { s = s + s; }"#).await;
    assert_eq!(kind, ScriptFailureKind::Terminated);
    assert!(message.contains("memory"), "{message}");
}

/// Rune vectors are reference-counted: forty `a = [a, a]` steps hold forty small vectors in the
/// VM but 2^40 nodes as a JSON tree. Marshalling that must be refused quickly, not walked until
/// the process is OOM-killed.
const SHARED_DAG: &str = "let a = [1]; for i in 0..40 { a = [a, a]; }";

#[tokio::test]
async fn a_shared_reference_dag_returned_is_terminated() {
    let started = std::time::Instant::now();
    let (kind, message) = failure(&format!("{SHARED_DAG} a")).await;
    assert_eq!(kind, ScriptFailureKind::Terminated, "{message}");
    assert!(message.contains("maximum marshalled size"), "{message}");
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
}

#[tokio::test]
async fn a_shared_reference_dag_stringified_is_an_error() {
    let started = std::time::Instant::now();
    let (kind, message) = failure(&format!("{SHARED_DAG} json_stringify(a)?")).await;
    assert_eq!(kind, ScriptFailureKind::Runtime, "{message}");
    assert!(message.contains("maximum marshalled size"), "{message}");
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
}

/// One call's own `timeout_ms` elapsing is a catchable `send` failure while the run still has
/// time — only the run's own deadline terminates it.
#[tokio::test]
async fn a_calls_own_timeout_stays_catchable() {
    let f = Fixture::start().await;
    f.set("/items/1", Behavior::Hang);
    let script_slug = slug("demo-script");
    let mut plan = plan_with_script(&f, &script_slug);
    for instance in plan.instances.values_mut() {
        for method in instance.methods.values_mut() {
            method.api_call.timeout_ms = Some(100);
        }
    }
    let budgets = Budgets {
        wall_clock: Some(std::time::Duration::from_secs(30)),
        ..Budgets::default()
    };
    let source = r#"let r = api_try("items", "item", #{id: "1"}).await?; r["error"]["kind"]"#;
    let value = run(&plan, budgets, &script_slug, &script_def(source))
        .await
        .expect("the script handles its own slow call");
    assert_eq!(value, serde_json::json!("send"));
}

#[tokio::test]
async fn api_many_of_nothing_is_an_empty_list() {
    let f = Fixture::start().await;
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);
    let source = r#"api_many("items", "item", []).await?"#;
    let value = run(&plan, Budgets::default(), &script_slug, &script_def(source))
        .await
        .expect("an empty batch is no error");
    assert_eq!(value, serde_json::json!([]));
}
