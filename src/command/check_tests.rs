use std::collections::BTreeSet;
use std::time::Duration;

use super::*;
use crate::model::{
    CommandDef, CommandParam, Param, ParamLocation, ParamType, RunnerSelector, Scope,
};

pub(crate) fn param(name: &str, ty: ParamType, required: bool) -> CommandParam {
    CommandParam {
        param: Param {
            name: name.to_owned(),
            location: ParamLocation::Local,
            ty,
            required,
            default: None,
            fixed: None,
            enum_values: None,
            description: None,
            position: 0,
        },
        pattern: None,
    }
}

pub(crate) fn def(script: &[&str], params: Vec<CommandParam>) -> CommandDef {
    CommandDef {
        access: crate::model::Access::Write,
        scope: Scope::Space,
        slug: "dig".parse().unwrap(),
        description: None,
        script: script.iter().map(|s| s.to_string()).collect(),
        params,
        env: Default::default(),
        vars: Default::default(),
        runner: RunnerSelector {
            labels: BTreeSet::from(["linux".to_owned()]),
            image: None,
        },
        max_duration: Duration::from_secs(10),
        queue_ttl: Duration::from_secs(10),
        max_output_bytes: 65536,
        setup: Vec::new(),
        output_schema: serde_json::json!({}),
        state: Default::default(),
    }
}

#[test]
fn state_keys_and_output_schema_are_checked() {
    let mut d = def(&["true"], vec![]);
    d.state.read = BTreeSet::from(["ci/a-b".to_owned(), "ci/a_b".to_owned(), "bad".to_owned()]);
    d.output_schema = serde_json::json!("nope");
    let all = check_def(&d).join("\n");
    assert!(all.contains("both arrive as SY_STATE_CI_A_B"), "{all}");
    assert!(all.contains("\"bad\" must be namespace/key"), "{all}");
    assert!(all.contains("output_schema must be"), "{all}");
}

#[test]
fn a_plain_definition_is_valid() {
    let d = def(
        &["dig +short \"$name\""],
        vec![param("name", ParamType::String, true)],
    );
    assert_eq!(check_def(&d), Vec::<String>::new());
}

#[test]
fn the_script_is_bounded() {
    assert!(!check_def(&def(&[], vec![])).is_empty());
    assert!(!check_def(&def(&["  "], vec![])).is_empty());
    assert!(!check_def(&def(&["a\0b"], vec![])).is_empty());
    let long = "x".repeat(4097);
    assert!(!check_def(&def(&[&long], vec![])).is_empty());
    let many: Vec<&str> = std::iter::repeat_n("true", 201).collect();
    assert!(!check_def(&def(&many, vec![])).is_empty());
}

#[test]
fn params_are_variables_no_other_variable_shadows() {
    for bad in [
        "1x",
        "a-b",
        "PATH",
        "path",
        "SY_RUN_ID",
        "ld_preload",
        "IFS",
    ] {
        let d = def(&["true"], vec![param(bad, ParamType::String, false)]);
        assert!(!check_def(&d).is_empty(), "{bad}");
    }
    let mut d = def(&["true"], vec![param("TOKEN", ParamType::String, false)]);
    d.vars.insert("TOKEN".into());
    assert!(
        check_def(&d)
            .iter()
            .any(|e| e.contains("also set by env or a param"))
    );
    let mut d = def(&["true"], vec![param("GREETING", ParamType::String, false)]);
    d.env.insert("GREETING".into(), "hi".into());
    assert!(
        check_def(&d)
            .iter()
            .any(|e| e.contains("name of an env variable"))
    );
    let mut d = def(&["true"], Vec::new());
    d.env.insert("REPO".into(), "x".into());
    d.vars.extend(["REPO".to_owned(), "SY_X".to_owned()]);
    let errors = check_def(&d).join("\n");
    assert!(
        errors.contains("\"REPO\" is also set") && errors.contains("reserved"),
        "{errors}"
    );
}

#[test]
fn env_names_are_checked() {
    for bad in ["lower", "LD_PRELOAD", "SY_X", "HOME", "A-B"] {
        let mut d = def(&["true"], vec![]);
        d.env.insert(bad.into(), "v".into());
        assert!(!check_def(&d).is_empty(), "{bad}");
    }
}

#[test]
fn runner_labels_and_limits_are_checked() {
    let mut d = def(&["true"], vec![]);
    d.runner.labels.insert("Bad Label".into());
    assert!(check_def(&d).iter().any(|e| e.starts_with("runner:")));
    let mut d = def(&["true"], vec![]);
    d.max_duration = Duration::ZERO;
    d.queue_ttl = Duration::from_secs(7200);
    d.max_output_bytes = 10;
    assert_eq!(check_def(&d).len(), 3);
}

#[test]
fn an_image_runs_only_in_the_space_and_without_labels() {
    let mut d = def(&["true"], vec![]);
    d.runner.labels.clear();
    d.runner.image = Some("busybox:1.36".into());
    assert_eq!(check_def(&d), Vec::<String>::new());
    d.runner.labels.insert("linux".into());
    assert!(check_def(&d).iter().any(|e| e.contains("must be empty")));
    d.runner.labels.clear();
    d.scope = Scope::User(uuid::Uuid::new_v4());
    assert!(check_def(&d).iter().any(|e| e.contains("k8s pool only")));
    d.scope = Scope::Space;
    d.runner.image = Some("Not An Image".into());
    assert!(check_def(&d).iter().any(|e| e.contains("image reference")));
}
