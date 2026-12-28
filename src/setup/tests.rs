use super::*;
use crate::model::{CheckoutStep, RunStep};

fn checkout(url: &str, r: GitRef, path: &str, auth: Option<&str>) -> SetupStep {
    SetupStep::Checkout(CheckoutStep {
        url: url.into(),
        git_ref: r,
        path: path.into(),
        depth: Some(1),
        auth: auth.map(Into::into),
        username: None,
    })
}

fn run(script: &[&str], cwd: &str) -> SetupStep {
    SetupStep::Run(RunStep {
        script: script.iter().map(|s| (*s).to_owned()).collect(),
        cwd: cwd.into(),
        env: BTreeMap::from([("A".into(), "1".into())]),
        vars: BTreeSet::from(["TOK".into()]),
        max_duration_ms: 5000,
    })
}

#[test]
fn the_rules_hold() {
    let params = BTreeMap::from([("r".to_owned(), true), ("free".to_owned(), false)]);
    let good = vec![
        checkout(
            "https://h.example/r.git",
            GitRef::Param { param: "r".into() },
            "app",
            Some("git"),
        ),
        run(&["make"], "app"),
    ];
    assert_eq!(check(&good, &params), Vec::<String>::new());
    let bad = vec![
        checkout(
            "http://h.example/r.git",
            GitRef::Static("-x".into()),
            "../up",
            None,
        ),
        checkout(
            "https://h/r",
            GitRef::Param {
                param: "free".into(),
            },
            ".claude/x",
            None,
        ),
        checkout(
            "https://h/r",
            GitRef::Param {
                param: "nope".into(),
            },
            "a",
            None,
        ),
        run(&[], "/abs"),
    ];
    let all = check(&bad, &params).join("\n");
    for needle in [
        "https",
        "ref \"-x\"",
        "relative path",
        "must have a pattern",
        "must not touch .claude",
        "not declared",
        "1-200 lines",
    ] {
        assert!(all.contains(needle), "{needle:?} not in:\n{all}");
    }
}

#[test]
fn rendering_masks_credentials_and_checks_refs() {
    let steps = vec![
        checkout(
            "https://h.example/r.git",
            GitRef::Param { param: "r".into() },
            "app",
            Some("git"),
        ),
        run(&["make"], "app"),
    ];
    let params = BTreeMap::from([("r".to_owned(), "main".to_owned())]);
    let creds = BTreeMap::from([("git".to_owned(), Secret::from_raw("gtok".to_owned()))]);
    let vars = BTreeMap::from([("TOK".to_owned(), Secret::from_raw("itok".to_owned()))]);
    let (wire, mask) = render(&steps, &params, &creds, &vars).unwrap();
    assert_eq!(
        mask,
        BTreeSet::from([TOKEN_VAR.to_owned(), "TOK".to_owned()])
    );
    match &wire[0] {
        wire::SetupStep::Checkout {
            git_ref,
            env,
            token_var,
            ..
        } => {
            assert_eq!(git_ref, "main");
            assert_eq!(env[TOKEN_VAR], "gtok");
            assert_eq!(token_var.as_deref(), Some(TOKEN_VAR));
        }
        other => panic!("{other:?}"),
    }
    match &wire[1] {
        wire::SetupStep::Run { env, argv, .. } => {
            assert_eq!(env["TOK"], "itok");
            assert_eq!(env["r"], "main");
            assert!(argv[3].contains("make"));
        }
        other => panic!("{other:?}"),
    }
    let bad = BTreeMap::from([("r".to_owned(), "a b".to_owned())]);
    assert!(matches!(
        render(&steps, &bad, &creds, &vars),
        Err(RenderError::BadRef { .. })
    ));
    assert!(matches!(
        render(&steps, &params, &BTreeMap::new(), &vars),
        Err(RenderError::MissingCredential { .. })
    ));
    assert!(matches!(
        render(&steps, &params, &creds, &BTreeMap::new()),
        Err(RenderError::MissingVar { .. })
    ));
}
