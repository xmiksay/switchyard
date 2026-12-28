//! An agent run's arguments (`{prompt?, skill?, vars?}`) and its run token — split from
//! `runtime::agent` to keep it under the line cap.

use base64::Engine;
use rand::RngCore;
use serde_json::{Value, json};

/// The prefix of a run token.
pub const RUN_TOKEN_PREFIX: &str = "sy_run_";

/// What a caller asks of an agent run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgentArgs {
    pub prompt: Option<String>,
    pub skill: Option<String>,
    pub vars: Value,
}

/// `{prompt?, skill?, vars?}` — anything else is refused.
pub fn parse_args(args: &Value) -> Result<AgentArgs, String> {
    let Some(obj) = args.as_object() else {
        return Err("the arguments must be an object {prompt?, skill?, vars?}".into());
    };
    if let Some(k) = obj
        .keys()
        .find(|k| !["prompt", "skill", "vars"].contains(&k.as_str()))
    {
        return Err(format!(
            "unknown argument {k:?} (expected prompt, skill, vars)"
        ));
    }
    let text = |k: &str| match obj.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("{k} must be a string")),
    };
    Ok(AgentArgs {
        prompt: text("prompt")?,
        skill: text("skill")?,
        vars: match obj.get("vars") {
            None | Some(Value::Null) => json!({}),
            Some(v) => v.clone(),
        },
    })
}

/// `sy_run_` + 32 random bytes, base64url.
pub fn mint_run_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    format!(
        "{RUN_TOKEN_PREFIX}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_strict() {
        let a = parse_args(&json!({"prompt": "p", "vars": {"n": 1}})).unwrap();
        assert_eq!(a.prompt.as_deref(), Some("p"));
        assert_eq!(a.vars, json!({"n": 1}));
        assert_eq!(parse_args(&json!({})).unwrap().vars, json!({}));
        assert!(parse_args(&json!({"other": 1})).is_err());
        assert!(parse_args(&json!({"prompt": 3})).is_err());
        assert!(parse_args(&json!([])).is_err());
        assert!(mint_run_token().starts_with(RUN_TOKEN_PREFIX));
        assert_ne!(mint_run_token(), mint_run_token());
    }
}
