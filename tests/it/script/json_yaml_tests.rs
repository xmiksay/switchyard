//! Integration tests for `script::serde_stdlib` exercised through `run_script`.

use switchyard::model::Budgets;

use super::support::{plan_with_script, run, script_def};
use crate::fixture::{Fixture, harness::slug};

#[tokio::test]
async fn json_round_trips_through_a_script() {
    let f = Fixture::start().await;
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);
    let script = script_def(
        r#"
        let built = #{name: "widget", tags: ["a", "b"], count: 3};
        let text = json_stringify(built)?;
        json_parse(text)?
        "#,
    );

    let value = run(&plan, Budgets::default(), &script_slug, &script)
        .await
        .expect("script succeeds");
    assert_eq!(
        value,
        serde_json::json!({"name": "widget", "tags": ["a", "b"], "count": 3})
    );
}

#[tokio::test]
async fn yaml_round_trips_through_a_script() {
    let f = Fixture::start().await;
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);
    let script = script_def(
        r#"
        let built = #{name: "widget", nested: #{ok: true}};
        yaml_parse(yaml_stringify(built)?)?
        "#,
    );

    let value = run(&plan, Budgets::default(), &script_slug, &script)
        .await
        .expect("script succeeds");
    assert_eq!(
        value,
        serde_json::json!({"name": "widget", "nested": {"ok": true}})
    );
}

#[tokio::test]
async fn invalid_json_is_an_err_naming_a_position() {
    let f = Fixture::start().await;
    let script_slug = slug("demo-script");
    let plan = plan_with_script(&f, &script_slug);
    // Propagated with `?` rather than matched, so the failure message can be inspected on the
    // Rust side, mirroring `tests/script.rs`'s `an_undeclared_name_is_refused_i1`.
    let script = script_def(r#"json_parse("{not valid")?"#);

    let err = run(&plan, Budgets::default(), &script_slug, &script)
        .await
        .expect_err("malformed JSON must fail the script once propagated");
    match err {
        switchyard::script::RunScriptError::Script(f) => {
            assert_eq!(f.kind, switchyard::script::ScriptFailureKind::Runtime);
            assert!(f.message.contains("line"), "{}", f.message);
        }
        other => panic!("expected a script failure, got {other:?}"),
    }
}
