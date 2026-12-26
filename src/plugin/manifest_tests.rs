use super::*;

const EXAMPLE: &str = include_str!("../../tests/fixtures/plugins/example/plugin.yaml");
const EXAMPLE_V2: &str = include_str!("../../tests/fixtures/plugins/example-v2/plugin.yaml");

fn example() -> Manifest {
    Manifest::parse(EXAMPLE).expect("the fixture parses")
}

fn problems(m: &Manifest) -> Vec<String> {
    m.validate("example").expect_err("must not validate")
}

#[test]
fn the_fixtures_validate() {
    example().validate("example").expect("v1 validates");
    let v2 = Manifest::parse(EXAMPLE_V2).expect("v2 parses");
    v2.validate("example").expect("v2 validates");
    assert_eq!(v2.version, "1.1.0");
}

#[test]
fn the_folder_must_be_the_plugin() {
    let errors = example().validate("other").expect_err("wrong folder");
    assert!(errors[0].contains("folder"), "{errors:?}");
}

#[test]
fn every_slug_carries_the_prefix() {
    let mut m = example();
    let script = m.pack.scripts.remove("example-old").expect("script");
    m.pack.scripts.insert("helper".into(), script);
    let mut hook = m.hooks.remove("example-events").expect("hook");
    hook.description = None;
    m.hooks.insert("examples-events".into(), hook);
    let errors = problems(&m);
    assert!(
        errors.iter().any(|e| e.contains("script \"helper\"")),
        "{errors:?}"
    );
    assert!(
        errors
            .iter()
            .any(|e| e.contains("hook \"examples-events\"")),
        "{errors:?}"
    );
    assert!(m.owns_slug("example") && m.owns_slug("example-x"));
    assert!(!m.owns_slug("examples") && !m.owns_slug("x-example"));
}

#[test]
fn a_hook_needs_an_existing_valid_preset() {
    let mut m = example();
    m.hooks.get_mut("example-events").expect("hook").preset = "nope".into();
    assert!(problems(&m).iter().any(|e| e.contains("no preset")));
    let mut m = example();
    // The signature header may not be kept.
    m.hooks.get_mut("example-events").expect("hook").headers = vec!["x-hub-signature-256".into()];
    assert!(problems(&m).iter().any(|e| e.contains("authenticates")));
}

#[test]
fn a_plugin_carries_no_commands() {
    let yaml = EXAMPLE.replace(
        "  endpoints:",
        "  commands:\n    example-cmd:\n      argv: [\"/bin/true\"]\n      max_duration: 5\n      queue_ttl: 5\n  endpoints:",
    );
    match Manifest::parse(&yaml) {
        Ok(m) => assert!(problems(&m).iter().any(|e| e.contains("commands"))),
        // A command shape the pack rejects is a refusal too.
        Err(e) => assert!(e.contains("command"), "{e}"),
    }
}

#[test]
fn no_credential_anywhere_in_the_manifest() {
    let yaml = EXAMPLE.replace(
        "description: The upstream's API key",
        "description: ghp_abcdefghijklmnopqrstuvwxyz0123456789",
    );
    let m = Manifest::parse(&yaml).expect("parses");
    assert!(problems(&m).iter().any(|e| e.contains("credential")));
}

#[test]
fn config_names_pack_objects_and_known_kinds() {
    let yaml = EXAMPLE.replace("instances: [example]", "instances: [nope]");
    let m = Manifest::parse(&yaml).expect("parses");
    assert!(problems(&m).iter().any(|e| e.contains("not in the pack")));
    let unknown = EXAMPLE.replace("kind: token", "kind: app_instance");
    assert!(Manifest::parse(&unknown).is_err());
    let extra = EXAMPLE.replace("kind: token", "kind: token\n    secret: nope");
    assert!(Manifest::parse(&extra).is_err());
}

#[test]
fn base_url_params_rewrite_the_service_and_its_origin() {
    let m = example();
    let pack = m.resolved_pack(&BTreeMap::new()).expect("defaults");
    assert_eq!(pack.services["example"].base_url, "https://api.example.com");
    let params = BTreeMap::from([("base_url".to_owned(), "https://git.local:8443/".to_owned())]);
    let pack = m.resolved_pack(&params).expect("param");
    let svc = &pack.services["example"];
    assert_eq!(svc.base_url, "https://git.local:8443");
    assert_eq!(
        svc.origin_allowlist,
        BTreeSet::from(["https://git.local:8443".to_owned()])
    );
    for bad in ["ftp://x", "https://u:p@x", "https://x/?a=1", "nope"] {
        let params = BTreeMap::from([("base_url".to_owned(), bad.to_owned())]);
        assert!(m.resolved_pack(&params).is_err(), "{bad}");
    }
    let params = BTreeMap::from([("token".to_owned(), "x".to_owned())]);
    assert!(m.resolved_pack(&params).is_err(), "a token is no parameter");
}

#[test]
fn a_path_prefix_token_needs_a_path_template() {
    let yaml = EXAMPLE.replace(
        "    value_template: \"{token}\"",
        "    value_template: \"bot{token}\"\n    placement: path_prefix",
    );
    let m = Manifest::parse(&yaml).expect("parses");
    assert!(problems(&m).iter().any(|e| e.contains("starts with '/'")));
}

#[test]
fn the_hook_verify_merges_the_extra_headers() {
    let v2 = Manifest::parse(EXAMPLE_V2).expect("v2 parses");
    let verify = v2.hook_verify("example-events").expect("verify");
    assert_eq!(verify.headers, vec!["user-agent".to_owned()]);
    assert_eq!(
        example()
            .hook_verify("example-events")
            .expect("v1")
            .headers
            .len(),
        0
    );
}

#[test]
fn every_param_must_convert() {
    let yaml = EXAMPLE.replace(
        "{name: event, location: local, type: string,",
        "{name: event, location: local, type: object,",
    );
    let m = Manifest::parse(&yaml).expect("parses");
    assert!(
        problems(&m).iter().any(|e| e.contains("param type")),
        "{:?}",
        problems(&m)
    );
}

/// Fáze 10: agents and skills are standalone definitions; a manifest with them is refused (they
/// used to be dropped silently on install).
#[test]
fn a_plugin_carries_no_agents_or_skills() {
    let mut m = example();
    let skill: crate::agent::SkillSpec =
        serde_json::from_value(serde_json::json!({"description": "d", "body": "b"}))
            .expect("skill");
    m.pack.skills.insert("example-skill".into(), skill);
    assert!(
        problems(&m)
            .iter()
            .any(|e| e.contains("no agents or skills")),
        "{:?}",
        problems(&m)
    );
}

/// Fáze 10: a plugin's script always states its output shape.
#[test]
fn a_plugin_script_needs_an_output_schema() {
    let mut m = example();
    m.pack
        .scripts
        .get_mut("example-normalize")
        .expect("script")
        .output_schema = None;
    assert!(
        problems(&m)
            .iter()
            .any(|e| e.contains("needs an output_schema")),
        "{:?}",
        problems(&m)
    );
}
