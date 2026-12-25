use serde_json::json;

use super::*;
use crate::command::check::tests::{def, param};
use crate::model::ParamType;

#[test]
fn params_become_variables_and_never_touch_the_script() {
    let mut name = param("name", ParamType::String, true);
    name.pattern = Some("[a-z.]+".into());
    let d = def(
        &["dig +short \"$name\"", "echo done"],
        vec![
            name,
            param("n", ParamType::Integer, false),
            param("flag", ParamType::Boolean, false),
        ],
    );
    let r = render(&d, &json!({"name": "example.com", "n": 3, "flag": true})).unwrap();
    assert_eq!(&r.argv[..3], &["/bin/sh", "-e", "-c"]);
    assert_eq!(
        r.argv[3],
        "printf '%s\\n' '$ dig +short \"$name\"' >&2\ndig +short \"$name\"\nprintf '%s\\n' '$ echo done' >&2\necho done\n"
    );
    assert_eq!(r.params_env["name"], "example.com");
    assert_eq!(r.params_env["n"], "3");
    assert_eq!(r.params_env["flag"], "true");
    assert!(!r.argv[3].contains("example.com"));
}

#[test]
fn a_quote_in_a_line_is_printed_not_evaluated() {
    assert_eq!(
        shell_script(&["echo 'x'".to_owned()]),
        "printf '%s\\n' '$ echo '\\''x'\\''' >&2\necho 'x'\n"
    );
}

#[test]
fn values_are_checked() {
    let mut name = param("name", ParamType::String, true);
    name.pattern = Some("[a-z]+".into());
    let d = def(
        &["true"],
        vec![name, param("items", ParamType::StringArray, false)],
    );
    let e = render(&d, &json!({"name": "Bad"})).unwrap_err();
    assert_eq!(e.param(), Some("name"));
    assert!(matches!(
        render(&d, &json!({"name": "a\u{0}b"})),
        Err(ArgError::Nul { .. })
    ));
    assert!(matches!(
        render(&d, &json!({"name": "ok", "items": ["a\nb"]})),
        Err(ArgError::Newline { .. })
    ));
    let r = render(&d, &json!({"name": "ok", "items": ["a", "b"]})).unwrap();
    assert_eq!(r.params_env["items"], "a\nb");
    assert!(matches!(
        render(&d, &json!({})),
        Err(ArgError::Args(ValidationError::MissingRequired { .. }))
    ));
    let big = "a".repeat(200 * 1024);
    assert!(matches!(
        render(&d, &json!({"name": big})),
        Err(ArgError::TooLarge { .. })
    ));
}
