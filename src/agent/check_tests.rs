use serde_json::json;

use super::*;

/// A valid agent spec for tests.
pub(crate) fn spec() -> AgentSpec {
    serde_json::from_value(json!({
        "model": "claude-x",
        "max_budget_usd": 1.0,
        "output_schema": {"type": "object"},
        "runner": {"labels": ["claude"]},
        "max_duration_ms": 60000,
        "queue_ttl_ms": 60000,
    }))
    .expect("spec")
}

#[test]
fn a_plain_agent_is_valid_and_defaults_apply() {
    let s = spec();
    assert_eq!(
        (s.runtime.as_str(), s.mode.as_str()),
        ("claude_code", "oneshot")
    );
    assert_eq!(check_agent(&s, 10.0), Vec::<String>::new());
}

#[test]
fn every_rule_is_reported() {
    let mut s = spec();
    s.mode = "chat".into();
    s.effort = Some("extreme".into());
    s.max_budget_usd = 50.0;
    s.prompt_template = "{{missing}}".into();
    s.allowed_tools = vec!["mcp__sy-other__x".into(), "a,b".into()];
    s.skills.insert("dup".into());
    s.subagents.insert(
        "dup".into(),
        crate::agent::spec::SubagentSpec {
            description: "d".into(),
            prompt: "p".into(),
            model: None,
            tools: vec![],
        },
    );
    s.output_schema = json!(1);
    let all = check_agent(&s, 10.0).join("\n");
    for needle in [
        "oneshot or session",
        "effort",
        "SY_AGENT_MAX_BUDGET_USD",
        "{{missing}}",
        "names endpoint \"other\"",
        "without NUL, newline or ','",
        "has the name of a skill",
        "output_schema",
    ] {
        assert!(all.contains(needle), "{needle:?} not in:\n{all}");
    }
}

#[test]
fn skills_are_bounded() {
    let ok = SkillSpec {
        description: "Review a PR".into(),
        body: "Steps".into(),
        files: [("a/b.md".to_owned(), "x".to_owned())].into(),
    };
    assert!(check_skill(&ok).is_empty());
    let bad = SkillSpec {
        description: "two\nlines".into(),
        body: String::new(),
        files: [
            ("../x".to_owned(), String::new()),
            ("SKILL.md".to_owned(), String::new()),
        ]
        .into(),
    };
    assert_eq!(check_skill(&bad).len(), 3);
}

#[test]
fn a_session_has_an_idle_timeout_and_no_schema_of_its_own() {
    let mut s = spec();
    s.mode = "session".into();
    let all = check_agent(&s, 10.0).join("\n");
    assert!(all.contains("no output_schema"), "{all}");
    assert!(all.contains("idle_timeout_ms is required"), "{all}");
    s.output_schema = serde_json::Value::Null;
    s.idle_timeout_ms = Some(2000);
    assert_eq!(check_agent(&s, 10.0), Vec::<String>::new());
    s.output_schema = json!({});
    s.workspace_ttl_ms = Some(60_000);
    assert_eq!(check_agent(&s, 10.0), Vec::<String>::new());
    s.idle_timeout_ms = Some(s.max_duration_ms + 1);
    s.workspace_ttl_ms = Some(30 * 24 * 3600 * 1000);
    let all = check_agent(&s, 10.0).join("\n");
    assert!(
        all.contains("idle_timeout_ms must be") && all.contains("workspace_ttl_ms"),
        "{all}"
    );
    let mut o = spec();
    o.idle_timeout_ms = Some(2000);
    o.output_schema = serde_json::Value::Null;
    let all = check_agent(&o, 10.0).join("\n");
    assert!(
        all.contains("session agent only") && all.contains("required for a oneshot"),
        "{all}"
    );
}

#[test]
fn a_tool_rule_that_reads_as_a_flag_is_refused() {
    let mut s = spec();
    s.allowed_tools = vec!["--max-budget-usd".into(), "1000".into()];
    s.disallowed_tools = vec!["-x".into()];
    let all = check_agent(&s, 10.0);
    assert_eq!(
        all.iter()
            .filter(|e| e.contains("must not start with '-'"))
            .count(),
        2,
        "{all:?}"
    );
    assert!(all.iter().all(|e| !e.contains("\"1000\"")), "{all:?}");
}

/// Issue #65: `memory` is optional (an older spec, and its hash, unchanged) and bounded.
#[test]
fn memory_limits_are_optional_and_bounded() {
    let s = spec();
    let text = serde_json::to_string(&s).expect("spec serializes");
    assert!(!text.contains("memory"), "{text}");
    assert_eq!(
        s.memory_limits(),
        crate::agent::memory::MemoryLimits::default()
    );
    let mut over = spec();
    over.memory = Some(crate::agent::memory::MemoryLimits {
        max_files: 101,
        max_bytes: 2 * 1024 * 1024,
    });
    assert_eq!(check_agent(&over, 10.0).len(), 2);
    let off: AgentSpec = serde_json::from_value(json!({
        "model": "claude-x",
        "max_budget_usd": 1.0,
        "output_schema": {"type": "object"},
        "runner": {"labels": ["claude"]},
        "max_duration_ms": 60000,
        "queue_ttl_ms": 60000,
        "memory": {"max_files": 0},
    }))
    .expect("spec");
    assert!(!off.memory_limits().enabled());
    assert!(check_agent(&off, 10.0).is_empty());
    let back: AgentSpec =
        serde_json::from_str(&serde_json::to_string(&off).expect("ser")).expect("de");
    assert_eq!(back, off);
}
