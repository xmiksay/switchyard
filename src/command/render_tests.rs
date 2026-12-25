use serde_json::json;

use super::*;
use crate::command::template::tests::{def, param};
use crate::model::ParamType;

fn dig() -> crate::model::CommandDef {
    def(
        &["/usr/bin/dig", "+short", "{name}", "--type={kind}"],
        vec![
            param("name", ParamType::String, true),
            param("kind", ParamType::String, false),
        ],
    )
}

#[test]
fn a_value_fills_only_its_element() {
    let argv = render(&dig(), &json!({"name": "a b; rm -rf /", "kind": "MX"})).unwrap();
    assert_eq!(
        argv,
        ["/usr/bin/dig", "+short", "a b; rm -rf /", "--type=MX"]
    );
}

#[test]
fn an_optional_element_without_a_value_is_dropped() {
    let argv = render(&dig(), &json!({"name": "example.com"})).unwrap();
    assert_eq!(argv, ["/usr/bin/dig", "+short", "example.com"]);
    let argv = render(&dig(), &json!({"name": "example.com", "kind": null})).unwrap();
    assert_eq!(argv.len(), 3);
}

#[test]
fn a_leading_dash_is_refused_unless_allowed() {
    let err = render(&dig(), &json!({"name": "-x"})).unwrap_err();
    assert_eq!(
        err,
        ArgError::LeadingDash {
            param: "name".into()
        }
    );
    assert_eq!(err.param(), Some("name"));
    // Not leading: inside `--type=` a dash is just text.
    assert!(render(&dig(), &json!({"name": "a", "kind": "-x"})).is_ok());
    let mut d = dig();
    d.params[0].allow_dash = true;
    assert!(render(&d, &json!({"name": "-x"})).is_ok());
}

#[test]
fn pattern_is_a_full_match() {
    let mut d = dig();
    d.params[0].pattern = Some("[a-z.]+".into());
    assert!(render(&d, &json!({"name": "example.com"})).is_ok());
    let err = render(&d, &json!({"name": "example.com/evil"})).unwrap_err();
    assert_eq!(
        err,
        ArgError::Pattern {
            param: "name".into()
        }
    );
}

#[test]
fn nul_is_refused() {
    let err = render(&dig(), &json!({"name": "a\u{0}b"})).unwrap_err();
    assert_eq!(
        err,
        ArgError::Nul {
            param: "name".into()
        }
    );
}

#[test]
fn a_string_array_expands_into_elements() {
    let d = def(
        &["/bin/ls", "-l", "{paths}"],
        vec![param("paths", ParamType::StringArray, false)],
    );
    let argv = render(&d, &json!({"paths": ["a", "b c"]})).unwrap();
    assert_eq!(argv, ["/bin/ls", "-l", "a", "b c"]);
    let err = render(&d, &json!({"paths": ["a", "-rf"]})).unwrap_err();
    assert!(matches!(err, ArgError::LeadingDash { .. }));
    assert_eq!(render(&d, &json!({})).unwrap(), ["/bin/ls", "-l"]);
}

#[test]
fn unknown_and_missing_args_are_refused() {
    assert!(matches!(
        render(&dig(), &json!({"name": "a", "extra": 1})),
        Err(ArgError::Args(_))
    ));
    assert!(matches!(render(&dig(), &json!({})), Err(ArgError::Args(_))));
}

#[test]
fn too_many_elements_are_refused() {
    let d = def(
        &["/bin/echo", "{xs}"],
        vec![param("xs", ParamType::StringArray, true)],
    );
    let many: Vec<String> = (0..100).map(|i| i.to_string()).collect();
    assert!(matches!(
        render(&d, &json!({"xs": many})),
        Err(ArgError::TooLarge { .. })
    ));
}

proptest::proptest! {
    #[test]
    fn a_value_never_splits_or_moves(value in "[a-z ;|&$`'\"]{1,40}") {
        let argv = render(&dig(), &json!({"name": value.clone()})).unwrap();
        proptest::prop_assert_eq!(argv.len(), 3);
        proptest::prop_assert_eq!(&argv[2], &value);
        proptest::prop_assert_eq!(&argv[0], "/usr/bin/dig");
    }
}

#[test]
fn an_empty_value_does_not_shield_the_next_from_the_dash_check() {
    let d = def(
        &["/bin/echo", "{a}{b}"],
        vec![
            param("a", ParamType::String, true),
            param("b", ParamType::String, true),
        ],
    );
    let err = render(&d, &json!({"a": "", "b": "-x"})).unwrap_err();
    assert_eq!(err, ArgError::LeadingDash { param: "b".into() });
    assert_eq!(
        render(&d, &json!({"a": "x", "b": "-y"})).unwrap(),
        ["/bin/echo", "x-y"]
    );
}
