//! The sandbox acceptance test (roadmap Fáze 1): a script reaches no filesystem, network,
//! process or environment — the names do not even resolve — and a runaway allocation or loop is
//! stopped. The exhaustive name list is the golden probe in `src/script/engine_tests.rs`; this
//! is the same promise checked end to end through `run_script`.

use switchyard::model::Budgets;
use switchyard::script::{RunScriptError, ScriptFailureKind};

use crate::fixture::{Fixture, harness::slug};
use crate::support::{plan_with_script, run, script_def};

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
