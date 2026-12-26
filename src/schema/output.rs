//! A command's or agent's `output_schema` (Rozhodnutí 7/Q5, R7/Q7): full JSON Schema (draft
//! 2020-12) through the `jsonschema` crate, never resolving a remote `$ref` — only `#…`
//! references inside the schema itself. [`check`] runs on every write, [`validate`] on every
//! result.

use serde_json::Value;

/// The largest schema accepted (its JSON text).
pub const MAX_SCHEMA_BYTES: usize = 64 * 1024;

fn refs_are_local(v: &Value) -> Result<(), String> {
    match v {
        Value::Object(map) => {
            for (k, val) in map {
                if (k == "$ref" || k == "$dynamicRef")
                    && !val.as_str().is_some_and(|r| r.starts_with('#'))
                {
                    return Err(format!(
                        "output_schema: {k} {val} must point inside the schema (#…)"
                    ));
                }
                if k == "$schema"
                    && val.as_str() != Some("https://json-schema.org/draft/2020-12/schema")
                {
                    return Err("output_schema: $schema must be draft 2020-12 (or omitted)".into());
                }
                refs_are_local(val)?;
            }
            Ok(())
        }
        Value::Array(items) => items.iter().try_for_each(refs_are_local),
        _ => Ok(()),
    }
}

fn compile(schema: &Value) -> Result<jsonschema::Validator, String> {
    jsonschema::draft202012::options()
        .build(schema)
        .map_err(|e| format!("output_schema is not a valid JSON Schema: {e}"))
}

/// The static rules: an object (or boolean) schema, at most [`MAX_SCHEMA_BYTES`], local `$ref`s
/// only, compilable as draft 2020-12.
pub fn check(schema: &Value) -> Result<(), String> {
    if !(schema.is_object() || schema.is_boolean()) {
        return Err("output_schema must be a JSON Schema object".into());
    }
    if schema.to_string().len() > MAX_SCHEMA_BYTES {
        return Err(format!(
            "output_schema is larger than {MAX_SCHEMA_BYTES} bytes"
        ));
    }
    refs_are_local(schema)?;
    compile(schema).map(|_| ())
}

/// Whether `value` conforms; `Err` lists the first few violations (paths and messages, never
/// the value itself beyond what the validator quotes).
pub fn validate(schema: &Value, value: &Value) -> Result<(), Vec<String>> {
    let validator = compile(schema).map_err(|e| vec![e])?;
    let errors: Vec<String> = validator
        .iter_errors(value)
        .take(10)
        .map(|e| format!("{}: {e}", e.instance_path()))
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// The MCP `outputSchema` of a tool: only an object schema qualifies (MCP's `structuredContent`
/// is an object).
pub fn mcp_output_schema(schema: &Value) -> Option<&Value> {
    (schema.get("type").and_then(Value::as_str) == Some("object")).then_some(schema)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn schemas_are_checked_and_values_validated() {
        let s =
            json!({"type": "object", "required": ["a"], "properties": {"a": {"type": "integer"}}});
        assert!(check(&s).is_ok());
        assert!(check(&json!({})).is_ok());
        assert!(check(&json!(3)).is_err());
        assert!(check(&json!({"$ref": "https://evil.example/s.json"})).is_err());
        assert!(check(&json!({"$defs": {"x": {"type": "string"}}, "$ref": "#/$defs/x"})).is_ok());
        assert!(check(&json!({"type": "nonsense"})).is_err());
        assert!(validate(&s, &json!({"a": 1})).is_ok());
        let errs = validate(&s, &json!({"a": "x"})).unwrap_err();
        assert!(errs[0].contains("/a"), "{errs:?}");
        assert!(validate(&json!({}), &Value::Null).is_ok());
        assert!(mcp_output_schema(&s).is_some());
        assert!(mcp_output_schema(&json!({})).is_none());
    }
}
