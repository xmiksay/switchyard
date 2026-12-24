//! `json_parse`/`json_stringify`/`json_stringify_pretty`/`yaml_parse`/`yaml_stringify` — all five
//! route through [`marshal`] in both directions, so one set of conversion rules governs every
//! serde format a script can reach. Each returns a Rune `Result` (`json_parse(s)?`): a parse
//! failure carries the line/column in its message and never panics.
//!
//! **No `yaml_stringify_pretty`.** `serde_norway` only emits block-style YAML, so a second name
//! would be a synonym, not a capability.

use rune::{ContextError, Module, Value};
use serde_json::Value as Json;

use super::marshal;

#[rune::function]
fn json_parse(s: &str) -> Result<Value, String> {
    let value: Json = serde_json::from_str(s).map_err(|e| {
        format!(
            "json_parse: invalid JSON at line {} column {}: {e}",
            e.line(),
            e.column()
        )
    })?;
    marshal::to_value(&value).map_err(|e| format!("json_parse: {e}"))
}

#[rune::function]
fn json_stringify(v: Value) -> Result<String, String> {
    let value = marshal::to_json(&v).map_err(|e| format!("json_stringify: {e}"))?;
    serde_json::to_string(&value).map_err(|e| format!("json_stringify: {e}"))
}

#[rune::function]
fn json_stringify_pretty(v: Value) -> Result<String, String> {
    let value = marshal::to_json(&v).map_err(|e| format!("json_stringify_pretty: {e}"))?;
    serde_json::to_string_pretty(&value).map_err(|e| format!("json_stringify_pretty: {e}"))
}

#[rune::function]
fn yaml_parse(s: &str) -> Result<Value, String> {
    // `serde_json::Value`'s `Deserialize` is deserializer-agnostic: one JSON shape for both.
    let value: Json = serde_norway::from_str(s).map_err(|e| {
        let pos = e
            .location()
            .map(|l| format!(" at line {} column {}", l.line(), l.column()))
            .unwrap_or_default();
        format!("yaml_parse: invalid YAML{pos}: {e}")
    })?;
    marshal::to_value(&value).map_err(|e| format!("yaml_parse: {e}"))
}

#[rune::function]
fn yaml_stringify(v: Value) -> Result<String, String> {
    let value = marshal::to_json(&v).map_err(|e| format!("yaml_stringify: {e}"))?;
    serde_norway::to_string(&value).map_err(|e| format!("yaml_stringify: {e}"))
}

pub fn register(module: &mut Module) -> Result<(), ContextError> {
    module.function_meta(json_parse)?;
    module.function_meta(json_stringify)?;
    module.function_meta(json_stringify_pretty)?;
    module.function_meta(yaml_parse)?;
    module.function_meta(yaml_stringify)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::script::engine::eval_for_test as eval;
    use serde_json::json;

    #[test]
    fn json_round_trips_through_an_object() {
        let v = eval(r#"json_stringify(json_parse("{\"a\":1,\"b\":[2,3]}")?)?"#).unwrap();
        assert_eq!(v, json!(r#"{"a":1,"b":[2,3]}"#));
    }

    #[test]
    fn json_stringify_pretty_indents() {
        let v = eval(r#"json_stringify_pretty(#{a: 1})?"#).unwrap();
        assert!(v.as_str().unwrap().contains('\n'));
    }

    #[test]
    fn invalid_json_is_an_err_naming_the_position() {
        let v = eval(r#"match json_parse("{not json") { Ok(_) => "ok", Err(e) => e }"#).unwrap();
        let msg = v.as_str().unwrap();
        assert!(msg.contains("line") && msg.contains("column"), "{msg}");
    }

    #[test]
    fn yaml_round_trips_through_an_object() {
        let v = eval(r#"yaml_parse(yaml_stringify(#{a: 1, b: "x"})?)?"#).unwrap();
        assert_eq!(v, json!({"a": 1, "b": "x"}));
    }

    #[test]
    fn invalid_yaml_is_an_err() {
        let v = eval(r#"yaml_parse("a: [1, 2").is_err()"#).unwrap();
        assert_eq!(v, json!(true));
    }
}
