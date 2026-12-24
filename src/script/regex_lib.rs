//! `regex_is_match`/`regex_find`/`regex_captures`/`regex_replace`/`regex_replace_all`/
//! `regex_split` over the `regex` crate — linear-time, no backtracking, so a crafted pattern cannot
//! hang a script by itself; the instruction and wall-clock budgets remain the backstop.
//!
//! **Compiled patterns are cached within one run.** [`RegexCache`] is created once per
//! [`register`] call — once per script run — and every closure below holds the same `Arc`.
//!
//! Every function returns a Rune `Result`: an invalid pattern is `Err` with `regex::Error`'s own
//! precise message. A miss is `()` (`regex_find`, `regex_captures`), never an error.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use regex::Regex;
use rune::{ContextError, Module, Value};
use serde_json::{Map, Value as Json};

use super::marshal;

#[derive(Clone, Default)]
struct RegexCache(Arc<Mutex<BTreeMap<String, Arc<Regex>>>>);

impl RegexCache {
    /// A poisoned mutex is recovered rather than propagated — this cache must never be the reason
    /// a script run dies uncleanly.
    fn get_or_compile(&self, pattern: &str) -> Result<Arc<Regex>, String> {
        let mut guard = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(re) = guard.get(pattern) {
            return Ok(Arc::clone(re));
        }
        let re = Arc::new(Regex::new(pattern).map_err(|e| format!("regex {pattern:?}: {e}"))?);
        guard.insert(pattern.to_owned(), Arc::clone(&re));
        Ok(re)
    }
}

fn captures_value(caps: &regex::Captures, re: &Regex) -> Result<Value, String> {
    let mut map = Map::new();
    for i in 0..caps.len() {
        if let Some(m) = caps.get(i) {
            map.insert(i.to_string(), Json::String(m.as_str().to_owned()));
        }
    }
    for name in re.capture_names().flatten() {
        if let Some(m) = caps.name(name) {
            map.insert(name.to_owned(), Json::String(m.as_str().to_owned()));
        }
    }
    marshal::to_value(&Json::Object(map)).map_err(|e| e.to_string())
}

fn unit() -> Result<Value, String> {
    rune::to_value(()).map_err(|e| e.to_string())
}

pub fn register(module: &mut Module) -> Result<(), ContextError> {
    let cache = RegexCache::default();

    let c = cache.clone();
    module
        .function(
            "regex_is_match",
            move |pattern: String, text: String| -> Result<bool, String> {
                Ok(c.get_or_compile(&pattern)?.is_match(&text))
            },
        )
        .build()?;

    let c = cache.clone();
    module
        .function(
            "regex_find",
            move |pattern: String, text: String| -> Result<Value, String> {
                match c.get_or_compile(&pattern)?.find(&text) {
                    Some(m) => rune::to_value(m.as_str()).map_err(|e| e.to_string()),
                    None => unit(),
                }
            },
        )
        .build()?;

    let c = cache.clone();
    module
        .function(
            "regex_captures",
            move |pattern: String, text: String| -> Result<Value, String> {
                let re = c.get_or_compile(&pattern)?;
                match re.captures(&text) {
                    Some(caps) => captures_value(&caps, &re),
                    None => unit(),
                }
            },
        )
        .build()?;

    let c = cache.clone();
    module
        .function(
            "regex_replace",
            move |pattern: String, text: String, replacement: String| -> Result<String, String> {
                let re = c.get_or_compile(&pattern)?;
                Ok(re.replacen(&text, 1, replacement.as_str()).into_owned())
            },
        )
        .build()?;

    let c = cache.clone();
    module
        .function(
            "regex_replace_all",
            move |pattern: String, text: String, replacement: String| -> Result<String, String> {
                let re = c.get_or_compile(&pattern)?;
                Ok(re.replace_all(&text, replacement.as_str()).into_owned())
            },
        )
        .build()?;

    module
        .function(
            "regex_split",
            move |pattern: String, text: String| -> Result<Value, String> {
                let re = cache.get_or_compile(&pattern)?;
                let parts = re
                    .split(&text)
                    .map(|s| Json::String(s.to_owned()))
                    .collect();
                marshal::to_value(&Json::Array(parts)).map_err(|e| e.to_string())
            },
        )
        .build()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::engine::eval_for_test as eval;
    use serde_json::json;

    #[test]
    fn get_or_compile_returns_the_same_compiled_pattern_on_repeat_calls() {
        let cache = RegexCache::default();
        let a = cache.get_or_compile(r"\d+").unwrap();
        let b = cache.get_or_compile(r"\d+").unwrap();
        assert!(Arc::ptr_eq(&a, &b));
    }

    #[test]
    fn is_match_and_find() {
        assert_eq!(
            eval(r#"regex_is_match("^\\d+$", "123")?"#).unwrap(),
            json!(true)
        );
        assert_eq!(
            eval(r#"regex_find("\\d+", "abc123def")?"#).unwrap(),
            json!("123")
        );
    }

    #[test]
    fn captures_include_numbered_and_named_groups() {
        let v = eval(r#"regex_captures("(?P<y>\\d{4})-(?P<m>\\d{2})", "2024-03")?"#).unwrap();
        assert_eq!(
            v,
            json!({"0": "2024-03", "1": "2024", "2": "03", "y": "2024", "m": "03"})
        );
    }

    #[test]
    fn no_match_yields_unit_not_an_error() {
        assert_eq!(eval(r#"regex_find("zzz", "abc")?"#).unwrap(), Json::Null);
    }

    #[test]
    fn replace_and_replace_all_and_split() {
        assert_eq!(
            eval(r#"regex_replace("a", "banana", "o")?"#).unwrap(),
            json!("bonana")
        );
        assert_eq!(
            eval(r#"regex_replace_all("a", "banana", "o")?"#).unwrap(),
            json!("bonono")
        );
        assert_eq!(
            eval(r#"regex_split(",", "a,b,c")?"#).unwrap(),
            json!(["a", "b", "c"])
        );
    }

    #[test]
    fn an_invalid_pattern_is_an_err() {
        assert_eq!(
            eval(r#"regex_is_match("(unclosed", "x").is_err()"#).unwrap(),
            json!(true)
        );
    }
}
