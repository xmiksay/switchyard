//! The claim × scope matrix (roadmap 2a "Hotovo").

use super::*;

fn slug(s: &str) -> Slug {
    s.parse().unwrap()
}

fn principal(user: Uuid, claims: &[&str]) -> Principal {
    let claims: Vec<String> = claims.iter().map(|s| s.to_string()).collect();
    Principal::user(user, Arc::new(Perms::parse(&claims)), EndpointGrants::All)
}

fn call(p: &Principal, scope: Scope, s: &str) -> bool {
    let s = slug(s);
    check(
        p,
        EndpointRef {
            slug: &s,
            scope: &scope,
        },
        "t",
        Verb::Call,
    )
    .is_ok()
}

fn review(p: &Principal, scope: Scope, s: &str) -> bool {
    let s = slug(s);
    check(
        p,
        EndpointRef {
            slug: &s,
            scope: &scope,
        },
        "t",
        Verb::Review,
    )
    .is_ok()
}

#[test]
fn parse_recognises_exactly_the_documented_values() {
    let p = Perms::parse(&[
        "member".into(),
        "editor".into(),
        "approver".into(),
        "admin".into(),
        "endpoint.crm.call".into(),
        "endpoint.crm.review".into(),
        "agent.bot.call".into(),
        "agent.bot.read".into(),
        "agent.bot.write".into(),
    ]);
    for role in [Role::Member, Role::Editor, Role::Approver, Role::Admin] {
        assert!(p.has(role));
    }
    assert!(p.endpoint_call(&slug("crm")));
    assert!(p.endpoint_review(&slug("crm")));
    assert!(
        p.agent_call(&slug("bot")) && p.agent_read(&slug("bot")) && p.agent_write(&slug("bot"))
    );
    assert_eq!(p.raw().len(), 9);
}

#[test]
fn near_miss_strings_grant_nothing() {
    let near_misses = [
        "Endpoint.x.call",
        "endpoint.x.call ",
        " endpoint.x.call",
        "endpoint.x.*",
        "endpoint.*.call",
        "endpoint.x",
        "endpoint.x.y.call",
        "endpoint..call",
        "endpoint.X.call",
        "endpoint.x.Call",
        "endpoint.x.read",
        "agent.x.review",
        "admin ",
        "Admin",
        "ADMIN",
        "admins",
        "member.x",
        "*",
        "",
    ];
    for value in near_misses {
        let p = Perms::parse(&[value.to_string()]);
        assert!(p.roles().is_empty(), "{value:?} granted a role");
        assert!(!p.endpoint_call(&slug("x")), "{value:?} granted call");
        assert!(!p.endpoint_review(&slug("x")), "{value:?} granted review");
        assert_eq!(p.raw(), [value.to_string()], "raw keeps the value");
    }
}

#[test]
fn space_endpoint_call_matrix() {
    let me = Uuid::new_v4();
    let cases: &[(&[&str], bool)] = &[
        (&["member"], false),
        (&["member", "editor"], false),
        (&["member", "endpoint.a.review"], false),
        (&["member", "endpoint.b.call"], false),
        (&["member", "endpoint.a.call"], true),
        (&["member", "approver"], true),
        (&["member", "admin"], true),
    ];
    for (claims, expected) in cases {
        let p = principal(me, claims);
        assert_eq!(call(&p, Scope::Space, "a"), *expected, "{claims:?}");
    }
}

#[test]
fn space_endpoint_review_matrix() {
    let me = Uuid::new_v4();
    let cases: &[(&[&str], bool)] = &[
        (&["member"], false),
        (&["member", "approver"], false),
        (&["member", "endpoint.a.call"], false),
        (&["member", "endpoint.b.review"], false),
        (&["member", "endpoint.a.review"], true),
        (&["member", "admin"], true),
    ];
    for (claims, expected) in cases {
        let p = principal(me, claims);
        assert_eq!(review(&p, Scope::Space, "a"), *expected, "{claims:?}");
    }
}

#[test]
fn claims_never_reach_another_users_personal_endpoint() {
    let me = Uuid::new_v4();
    let other = Scope::User(Uuid::new_v4());
    let everything = [
        "member",
        "editor",
        "approver",
        "admin",
        "endpoint.a.call",
        "endpoint.a.review",
    ];
    let p = principal(me, &everything);
    assert!(!call(&p, other, "a"));
    assert!(review(&p, other, "a"), "admin reads personal runs");
    let not_admin = principal(
        me,
        &["member", "approver", "endpoint.a.call", "endpoint.a.review"],
    );
    assert!(!call(&not_admin, other, "a"));
    assert!(!review(&not_admin, other, "a"));
    assert!(!can_read(&not_admin, &other));
    assert_eq!(can_write(&p, &other), Err(Denied::NotFound));
    assert_eq!(can_test_run(&p, &other), Err(Denied::NotFound));
}

#[test]
fn the_owner_needs_no_claims_in_their_own_space() {
    let me = Uuid::new_v4();
    let mine = Scope::User(me);
    let p = principal(me, &["member"]);
    assert!(call(&p, mine, "a"));
    assert!(review(&p, mine, "a"));
    assert!(can_read(&p, &mine));
    assert_eq!(can_write(&p, &mine), Ok(()));
    assert_eq!(can_test_run(&p, &mine), Ok(()));
}

#[test]
fn editor_and_admin_write_the_space() {
    let me = Uuid::new_v4();
    for claims in [
        &["member"][..],
        &["member", "approver"],
        &["member", "endpoint.a.call"],
    ] {
        let p = principal(me, claims);
        assert!(can_read(&p, &Scope::Space), "{claims:?}");
        assert_eq!(
            can_write(&p, &Scope::Space),
            Err(Denied::Forbidden),
            "{claims:?}"
        );
    }
    assert_eq!(
        can_write(&principal(me, &["member", "admin"]), &Scope::Space),
        Ok(())
    );
    assert_eq!(
        can_write(&principal(me, &["member", "editor"]), &Scope::Space),
        Ok(())
    );
}

#[test]
fn external_apps_are_space_only_and_admins() {
    let me = Uuid::new_v4();
    let admin = principal(me, &["member", "admin"]);
    let editor = principal(me, &["member", "editor"]);
    assert_eq!(can_write_external_app(&admin, &Scope::Space), Ok(()));
    assert_eq!(
        can_write_external_app(&editor, &Scope::Space),
        Err(Denied::Forbidden)
    );
    // Not even its own owner or an admin gets a personal one.
    assert_eq!(
        can_write_external_app(&admin, &Scope::User(me)),
        Err(Denied::Forbidden)
    );
    assert_eq!(
        can_write_external_app(&editor, &Scope::User(me)),
        Err(Denied::Forbidden)
    );
}

#[test]
fn space_test_runs_take_approver_or_admin() {
    let me = Uuid::new_v4();
    assert_eq!(
        can_test_run(&principal(me, &["member", "editor"]), &Scope::Space),
        Err(Denied::Forbidden)
    );
    assert!(can_test_run(&principal(me, &["member", "approver"]), &Scope::Space).is_ok());
    assert!(can_test_run(&principal(me, &["member", "admin"]), &Scope::Space).is_ok());
}

#[test]
fn token_grants_narrow_even_admin() {
    let me = Uuid::new_v4();
    let mut p = principal(me, &["member", "admin"]);
    p.endpoint_grants = EndpointGrants::Only([slug("b")].into());
    assert!(!call(&p, Scope::Space, "a"));
    assert!(call(&p, Scope::Space, "b"));
    assert!(
        !call(&p, Scope::User(me), "a"),
        "grants apply to personal too"
    );
    p.endpoint_grants = EndpointGrants::Only(BTreeSet::new());
    assert!(
        !call(&p, Scope::Space, "b"),
        "empty grant set reaches nothing"
    );
}

#[test]
fn cli_may_do_everything() {
    let cli = Principal::cli();
    let other = Scope::User(Uuid::new_v4());
    assert!(call(&cli, other, "a") && call(&cli, Scope::Space, "a"));
    assert!(can_read(&cli, &other));
    assert!(can_write(&cli, &Scope::Space).is_ok() && can_write(&cli, &other).is_ok());
}

#[test]
fn run_visibility() {
    let me = Uuid::new_v4();
    let someone = Uuid::new_v4();
    let a = slug("a");
    let space_run = |initiator| RunRef {
        scope: &Scope::Space,
        initiator: Some(initiator),
        initiator_token: None,
        endpoint_slug: Some(&a),
        ancestor_endpoints: &[],
        trigger: None,
        agent: None,
        session: false,
    };
    let member = principal(me, &["member"]);
    assert!(
        can_read_run(&member, space_run(me)),
        "initiator reads own run"
    );
    assert!(!can_read_run(&member, space_run(someone)));
    let approver = principal(me, &["member", "approver"]);
    assert!(
        !can_read_run(&approver, space_run(someone)),
        "approver needs review"
    );
    let reviewer = principal(me, &["member", "endpoint.a.review"]);
    assert!(can_read_run(&reviewer, space_run(someone)));
    let no_endpoint = RunRef {
        scope: &Scope::Space,
        initiator: Some(someone),
        initiator_token: None,
        endpoint_slug: None,
        ancestor_endpoints: &[],
        trigger: None,
        agent: None,
        session: false,
    };
    assert!(!can_read_run(&reviewer, no_endpoint));
    let admin = principal(me, &["member", "admin"]);
    assert!(can_read_run(&admin, space_run(someone)));
    let other_personal = Scope::User(someone);
    let personal_run = RunRef {
        scope: &other_personal,
        initiator: Some(someone),
        initiator_token: None,
        endpoint_slug: Some(&a),
        ancestor_endpoints: &[],
        trigger: None,
        agent: None,
        session: false,
    };
    assert!(
        !can_read_run(&reviewer, personal_run),
        "review never reaches personal runs"
    );
    assert!(can_read_run(&admin, personal_run));
    let mine = Scope::User(me);
    let my_run = RunRef {
        scope: &mine,
        initiator: None,
        initiator_token: None,
        endpoint_slug: None,
        ancestor_endpoints: &[],
        trigger: None,
        agent: None,
        session: false,
    };
    assert!(can_read_run(&member, my_run));
}

/// R2d/O3: a child run's log flows up — a reviewer of any ancestor's endpoint reads it; a reviewer
/// of the child's endpoint never reads the parent.
#[test]
fn run_visibility_flows_up_the_tree() {
    let me = Uuid::new_v4();
    let someone = Uuid::new_v4();
    let (a, b) = (slug("a"), slug("b"));
    let ancestors = [a.clone()];
    let child = RunRef {
        scope: &Scope::Space,
        initiator: Some(someone),
        initiator_token: None,
        endpoint_slug: Some(&b),
        ancestor_endpoints: &ancestors,
        trigger: None,
        agent: None,
        session: false,
    };
    let parent = RunRef {
        scope: &Scope::Space,
        initiator: Some(someone),
        initiator_token: None,
        endpoint_slug: Some(&a),
        ancestor_endpoints: &[],
        trigger: None,
        agent: None,
        session: false,
    };
    let review_a = principal(me, &["member", "endpoint.a.review"]);
    let review_b = principal(me, &["member", "endpoint.b.review"]);
    assert!(can_read_run(&review_a, child) && can_read_run(&review_a, parent));
    assert!(can_read_run(&review_b, child));
    assert!(!can_read_run(&review_b, parent));
}

#[test]
fn a_space_token_calls_only_its_space_endpoints_and_reads_only_its_runs() {
    let token = Uuid::new_v4();
    let p = Principal::space_token(token, [slug("a")].into());
    assert!(call(&p, Scope::Space, "a"));
    assert!(!call(&p, Scope::Space, "b"), "outside its grant list");
    assert!(!review(&p, Scope::Space, "a"), "never reviews");
    let personal = Scope::User(Uuid::new_v4());
    assert!(!call(&p, personal, "a"), "never anything personal");
    assert!(!p.is_cli() && !p.is_admin() && p.user_id().is_none());
    assert!(!can_read(&p, &Scope::Space));
    assert_eq!(can_write(&p, &Scope::Space), Err(Denied::NotFound));
    assert_eq!(can_test_run(&p, &Scope::Space), Err(Denied::NotFound));
    assert!(can_approve(&p).is_err() && can_discard(&p).is_err());
    let a = slug("a");
    let own = |t| RunRef {
        scope: &Scope::Space,
        initiator: None,
        initiator_token: t,
        endpoint_slug: Some(&a),
        ancestor_endpoints: &[],
        trigger: None,
        agent: None,
        session: false,
    };
    assert!(can_read_run(&p, own(Some(token))));
    assert!(!can_read_run(&p, own(Some(Uuid::new_v4()))));
    assert!(!can_read_run(&p, own(None)));
}

#[test]
fn a_space_trigger_calls_no_endpoint() {
    let trigger = Principal::space_trigger(Uuid::new_v4());
    let e: Slug = "a".parse().unwrap();
    let target = EndpointRef {
        slug: &e,
        scope: &Scope::Space,
    };
    assert!(check(&trigger, target, "", Verb::Call).is_err());
    assert!(!owner_may_call(&trigger, &e));
    assert_eq!(trigger.user_id(), None);
}
