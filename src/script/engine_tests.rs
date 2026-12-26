use super::*;
use serde_json::json;
use tokio::sync::mpsc;

/// One probe per host function and stdlib entry point, plus Rune `std` samples and the names
/// that must stay **absent** (filesystem, environment, processes, network, clocks, randomness,
/// `eval`). `present` means the name resolved — compile succeeded and the run did not fail on a
/// missing function — not that the call itself succeeded (the host bridge here is closed). Sorted
/// by probe text so the golden file diffs stably.
const PROBES: &[&str] = &[
    // host API (bindings::BINDING_NAMES)
    "agent(\"a\", #{})",
    "agent_status(\"id\")",
    "agent_send(\"id\", \"t\")",
    "api(\"a\", #{})",
    "api_many(\"a\", [])",
    "api_try(\"a\", #{})",
    "command(\"c\", #{})",
    "endpoint(\"a\", \"t\", #{})",
    "event()",
    "state_cas(\"ns\", \"k\", 0, 1, #{})",
    "state_compare(\"ns\", \"k\", \"pin\")",
    "state_delete(\"ns\", \"k\")",
    "state_get(\"ns\", \"k\")",
    "state_set(\"ns\", \"k\", 1, #{})",
    // dates
    "execution_start()",
    "now()",
    "parse_timestamp(\"2024-01-01T00:00:00Z\")",
    "parse_date(\"2024-01-01\", \"%Y-%m-%d\")",
    "is_valid_timestamp(\"x\")",
    "is_valid_date(\"x\", \"%Y\")",
    "now().to_rfc3339()",
    "now().format(\"%Y\")",
    "now().year()",
    "now().month()",
    "now().day()",
    "now().hour()",
    "now().minute()",
    "now().second()",
    "now().weekday()",
    "now().unix_seconds()",
    "now().is_between(now(), now())",
    "now() + days(1)",
    "now() - now()",
    "now() < now()",
    "now() == now()",
    "days(1)",
    "hours(1)",
    "minutes(1)",
    "seconds(1)",
    "millis(1)",
    "days(1).whole_days()",
    "hours(1).whole_hours()",
    "minutes(1).whole_minutes()",
    "seconds(1).whole_seconds()",
    "millis(1).whole_millis()",
    "days(1) - hours(1)",
    // serde_stdlib
    "json_parse(\"{}\")",
    "json_stringify(#{})",
    "json_stringify_pretty(#{})",
    "yaml_parse(\"a: 1\")",
    "yaml_stringify(#{a: 1})",
    // regex_lib
    "regex_is_match(\"a\", \"a\")",
    "regex_find(\"a\", \"a\")",
    "regex_captures(\"a\", \"a\")",
    "regex_replace(\"a\", \"a\", \"b\")",
    "regex_replace_all(\"a\", \"a\", \"b\")",
    "regex_split(\",\", \"a,b\")",
    // text
    "parse_int_or(\"1\", 0)",
    "parse_float_or(\"1.0\", 0.0)",
    "round_to(1.005, 2)",
    "clamp(1, 0, 2)",
    "format_thousands(1000)",
    "format_precision(1.0, 2)",
    "pad_start(\"1\", 3, \"0\")",
    "pad_end(\"1\", 3, \"0\")",
    "safe_slice(\"hello\", 0, 2)",
    // Rune std samples
    "\"hello\".contains(\"ell\")",
    "[3, 1, 2].len()",
    "#{a: 1}.get(\"a\")",
    "Some(1).unwrap()",
    "\"5\".parse::<i64>()",
    "println!(\"x\")",
    "dbg(1)",
    // must stay absent
    "timestamp()",
    "eval(\"1\")",
    "std::fs::read_to_string(\"/etc/passwd\")",
    "std::env::var(\"HOME\")",
    "std::process::Command::new(\"/bin/sh\")",
    "std::net::TcpStream::connect(\"127.0.0.1:1\")",
    "std::time::Instant::now()",
    "std::rand::random()",
    "std::http::get(\"http://example.com\")",
];

fn probe_context() -> Context {
    let (tx, _rx) = mpsc::unbounded_channel();
    let host = Host {
        tx,
        terminated: Arc::new(std::sync::Mutex::new(None)),
        event: None,
    };
    build_context(Some(host), Utc::now(), BTreeMap::new()).expect("context builds")
}

fn present(context: &Context, expr: &str) -> bool {
    let Ok(compiled) = compile(context, expr, &[]) else {
        return false;
    };
    let runtime = Arc::new(context.runtime().expect("runtime"));
    match futures::executor::block_on(execute(runtime, compiled.unit)) {
        Ok(_) => true,
        Err(e) => !e.to_string().starts_with("Missing"),
    }
}

#[test]
fn registered_functions_match_the_committed_golden_file() {
    let context = probe_context();
    let mut sorted: Vec<&str> = PROBES.to_vec();
    sorted.sort_unstable();
    let report: String = sorted
        .iter()
        .map(|expr| {
            let mark = if present(&context, expr) {
                "present"
            } else {
                "absent "
            };
            format!("{mark}: {expr}\n")
        })
        .collect();
    let golden = include_str!("engine_probe.golden");
    assert_eq!(
        report, golden,
        "the script-visible function set changed — if deliberate, update \
         src/script/engine_probe.golden; if not, a module registration regressed"
    );
}

#[test]
fn binding_names_all_resolve() {
    let context = probe_context();
    for name in bindings::BINDING_NAMES {
        let probe = PROBES
            .iter()
            .find(|p| p.starts_with(&format!("{name}(")))
            .expect("every binding has a probe");
        assert!(present(&context, probe), "{name} must be registered");
    }
}

#[test]
fn an_infinite_loop_stops_on_the_instruction_budget() {
    let failure = eval_for_test("let i = 0; loop { i += 1; }").unwrap_err();
    assert_eq!(failure.kind, ScriptFailureKind::Terminated);
    assert!(
        failure.message.contains("instructions"),
        "{}",
        failure.message
    );
}

#[test]
fn an_allocation_over_the_memory_limit_stops_the_script() {
    let failure = eval_for_test(r#"let s = "x"; loop { s = s + s; }"#).unwrap_err();
    assert_eq!(failure.kind, ScriptFailureKind::Terminated);
    assert!(failure.message.contains("memory"), "{}", failure.message);
}

#[test]
fn a_module_declaration_cannot_load_a_file() {
    let failure = eval_for_test("mod secrets;\n1").unwrap_err();
    assert_eq!(failure.kind, ScriptFailureKind::Compile);
}

#[test]
fn compile_reports_the_syntax_errors_position() {
    let failure = eval_for_test("let x = 1;\nlet y = ;\n").unwrap_err();
    assert_eq!(failure.kind, ScriptFailureKind::Compile);
    assert_eq!(failure.line, Some(2));
    assert!(failure.snippet.is_some());
}

#[test]
fn a_runtime_error_reports_its_line() {
    let failure = eval_for_test("let x = 1;\nlet y = x + \"a\";\ny").unwrap_err();
    assert_eq!(failure.kind, ScriptFailureKind::Runtime);
    assert_eq!(failure.line, Some(2));
}

#[test]
fn params_are_locals_and_a_typo_is_a_compile_error_on_the_right_line() {
    let context = build_context(
        None,
        Utc::now(),
        BTreeMap::from([("project_id".into(), json!(1))]),
    )
    .unwrap();
    let params = ["project_id".to_owned()];
    assert!(compile(&context, "project_id + 1", &params).is_ok());
    let failure = compile(&context, "let a = 1;\nproject_idd + 1", &params)
        .err()
        .expect("unknown variable");
    assert_eq!(failure.kind, ScriptFailureKind::Compile);
    assert_eq!(failure.line, Some(2));
}

#[test]
fn a_param_name_that_is_not_an_identifier_is_refused() {
    let context = build_context(None, Utc::now(), BTreeMap::new()).unwrap();
    let params = ["x\"); evil(); (\"".to_owned()];
    assert!(compile(&context, "1", &params).is_err());
}

#[test]
fn a_top_level_err_fails_the_run_with_its_message() {
    let failure = eval_for_test(r#"Err(#{kind: "http_status", message: "boom"})?; 1"#).unwrap_err();
    assert_eq!(failure.kind, ScriptFailureKind::Runtime);
    assert_eq!(failure.message, "http_status: boom");
    assert_eq!(eval_for_test("Ok(5)").unwrap(), json!(5));
}

#[test]
fn a_missing_object_field_is_an_error_not_unit() {
    let failure = eval_for_test("let m = #{a: 1}; m.b").unwrap_err();
    assert_eq!(failure.kind, ScriptFailureKind::Runtime);
}

/// The examples in `docs/scripting.md` compile against the real context (with the host API), so
/// the reference cannot silently drift into syntax Rune rejects.
#[test]
fn the_scripting_reference_examples_compile() {
    let context = probe_context();
    let params = [
        "labels".to_owned(),
        "id".to_owned(),
        "item".to_owned(),
        "event_id".to_owned(),
    ];
    for example in [
        r#"let body = #{ name: "x" };
           match labels { () => (), l => { body.labels = l; } };
           body"#,
        r#"let item = api("get", #{ id: "3" }).await?;
           let maybe = match api("get", #{ id: "4" }).await {
               Ok(v) => v,
               Err(e) => match e.status { 404 => (), _ => return Err(e) },
           };
           maybe"#,
        r#"api("update", #{ id: id, labels: labels }).await?"#,
        r#"let r = api_try("get", #{ id: "999" }).await?;
           if r.ok { r.value } else { r.error.kind }"#,
        r#"let seen = state_get("github", "processed").await?;
           let (ids, version) = match seen { () => ([], 0), s => (s.value, s.version) };
           ids.push(event_id);
           if !state_cas("github", "processed", version, ids, #{ttl: days(7)}).await? {
               return Err("lost a race with another run; retry");
           }"#,
        r#"let age = now() - parse_timestamp(item.created_at)?;
           if age.whole_days() > 30 { "stale" } else { "fresh" }"#,
        r#"match regex_captures("(?P<year>\\d{4})-(?P<month>\\d{2})", item.date)? {
               () => "no date",
               m => `${m.year}/${m.month}`,
           }"#,
    ] {
        if let Err(e) = compile(&context, example, &params) {
            panic!("{example}\n→ {e:?}");
        }
    }
}

#[test]
fn the_pure_reference_examples_run() {
    let labels_example = r#"let labels = (); let body = #{ name: "x" };
        match labels { () => (), l => { body.labels = l; } }
        let other = #{ name: "y" }; let l2 = ["a"];
        match l2 { () => (), l => { other.labels = l; } };
        [body, other]"#;
    assert_eq!(
        eval_for_test(labels_example).unwrap(),
        json!([{"name": "x"}, {"name": "y", "labels": ["a"]}])
    );
    let regex_example = r#"let item = #{date: "2024-03-05"};
        match regex_captures("(?P<year>\\d{4})-(?P<month>\\d{2})", item.date)? {
            () => "no date",
            m => `${m.year}/${m.month}`,
        }"#;
    assert_eq!(eval_for_test(regex_example).unwrap(), json!("2024/03"));
}
