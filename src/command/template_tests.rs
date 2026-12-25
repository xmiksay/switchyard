use std::time::Duration;

use super::*;
use crate::model::{CommandDef, CommandParam, Param, ParamLocation, ParamType, Scope};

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
        allow_dash: false,
        pattern: None,
    }
}

pub(crate) fn def(argv: &[&str], params: Vec<CommandParam>) -> CommandDef {
    CommandDef {
        scope: Scope::Space,
        slug: "dig".parse().unwrap(),
        description: None,
        argv: argv.iter().map(|s| s.to_string()).collect(),
        params,
        env: Default::default(),
        env_from: Default::default(),
        max_duration: Duration::from_secs(10),
        queue_ttl: Duration::from_secs(10),
        max_output_bytes: 65536,
    }
}

#[test]
fn parses_placeholders_and_escaped_braces() {
    assert_eq!(
        parse_element("--x={a}-{b}").unwrap(),
        vec![
            Segment::Literal("--x=".into()),
            Segment::Param("a".into()),
            Segment::Literal("-".into()),
            Segment::Param("b".into()),
        ]
    );
    assert_eq!(
        parse_element("{{lit}}").unwrap(),
        vec![Segment::Literal("{lit}".into())]
    );
    assert!(parse_element("{oops").is_err());
    assert!(parse_element("{bad name}").is_err());
    assert!(parse_element("a}b").is_err());
}

#[test]
fn program_must_be_absolute_and_normalized() {
    assert!(check_program("/usr/bin/dig").is_ok());
    for bad in [
        "dig",
        "./dig",
        "/usr/bin/../sbin/x",
        "/usr//bin/dig",
        "/usr/bin/",
        "/",
        "/usr/./bin",
        "/usr/bin/{x}",
        "/usr/bin/d\0ig",
    ] {
        assert!(check_program(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn env_names_are_checked() {
    assert!(check_env_name("API_TOKEN").is_ok());
    assert!(check_env_name("LD_PRELOAD").is_err());
    assert!(check_env_name("lower").is_err());
    assert!(check_env_name("1X").is_err());
}

#[test]
fn a_valid_definition_has_no_errors() {
    let d = def(
        &["/usr/bin/dig", "+short", "{name}", "--type={kind}"],
        vec![
            param("name", ParamType::String, true),
            param("kind", ParamType::String, false),
        ],
    );
    assert!(check_def(&d).is_empty(), "{:?}", check_def(&d));
}

#[test]
fn definition_errors_are_all_reported() {
    let mut d = def(
        &["dig", "{missing}", "x{files}"],
        vec![
            param("files", ParamType::StringArray, false),
            param("unused", ParamType::String, false),
        ],
    );
    d.env.insert("LD_PRELOAD".into(), "x".into());
    d.env.insert("TOKEN".into(), "x".into());
    d.env_from.insert("TOKEN".into(), "crm".parse().unwrap());
    d.max_duration = Duration::from_millis(10);
    d.params[0].pattern = Some("(".into());
    let errors = check_def(&d).join("\n");
    for needle in [
        "absolute path",
        "{missing}",
        "whole element",
        "\"unused\" is not used",
        "LD_*",
        "also set by env_from",
        "max_duration",
        "pattern",
    ] {
        assert!(errors.contains(needle), "{needle} not in {errors}");
    }
}
