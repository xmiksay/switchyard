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
    s.mode = "session".into();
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
        "only oneshot",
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
