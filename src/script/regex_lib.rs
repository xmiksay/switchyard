//! `regex_is_match`/`regex_find`/`regex_captures`/`regex_replace`/`regex_replace_all`/
//! `regex_split` over the `regex` crate — linear-time, no backtracking, so a crafted pattern cannot
//! hang a script by itself; the instruction and wall-clock budgets remain the backstop.
//!
//! **Compiled patterns are cached within one run.** [`RegexCache`] is created once per
//! [`register`] call — once per script run — and every closure below holds the same `Arc`.
//! A compiled regex lives outside Rune's memory limit, so each is capped at [`SIZE_LIMIT`] and
//! the cache at [`MAX_CACHED`] patterns (past it, a new pattern is compiled but not kept).
//!
//! Every function returns a Rune `Result`: an invalid pattern is `Err` with `regex::Error`'s own
//! precise message. A miss is `()` (`regex_find`, `regex_captures`), never an error.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use regex::{Regex, RegexBuilder};
use rune::runtime::VmResult;
use rune::{ContextError, Module, Value};
use serde_json::{Map, Value as Json};

use super::marshal;

/// The most a compiled pattern may take (the `regex` crate's default is 10 MiB).
const SIZE_LIMIT: usize = 1 << 20;
/// The most patterns one run keeps compiled.
const MAX_CACHED: usize = 64;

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
        let re = RegexBuilder::new(pattern)
            .size_limit(SIZE_LIMIT)
            .build()
            .map_err(|e| format!("regex {pattern:?}: {e}"))?;
        let re = Arc::new(re);
        if guard.len() < MAX_CACHED {
            guard.insert(pattern.to_owned(), Arc::clone(&re));
        }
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

/// `regex`'s own `replace`/`replace_all` build an untracked `std` string whose size is the input
/// times the replacement — a script could get far past the memory limit in one host call. This
/// is the same loop, written into a `rune::alloc` string so the output counts against the limit.
/// Every capture group lies inside the whole match, so one expansion is at most
/// `replacement.len() + refs × match.len()` bytes; that is reserved (and charged) before
/// expanding, which also bounds the untracked `scratch` buffer.
fn replace_tracked(
    re: &Regex,
    text: &str,
    replacement: &str,
    max_matches: usize,
) -> Result<rune::alloc::String, rune::alloc::Error> {
    let refs = replacement.matches('$').count();
    let mut out = rune::alloc::String::try_with_capacity(text.len())?;
    let mut scratch = String::new();
    let mut last = 0;
    for caps in re.captures_iter(text).take(max_matches) {
        let Some(m) = caps.get(0) else { continue };
        out.try_push_str(&text[last..m.start()])?;
        let bound = refs
            .saturating_mul(m.len())
            .saturating_add(replacement.len())
            .min(isize::MAX as usize / 2);
        out.try_reserve(bound)?;
        scratch.clear();
        caps.expand(replacement, &mut scratch);
        out.try_push_str(&scratch)?;
        last = m.end();
    }
    out.try_push_str(&text[last..])?;
    Ok(out)
}

fn replace_fn(
    cache: RegexCache,
    max_matches: usize,
) -> impl Fn(String, String, String) -> VmResult<Result<rune::alloc::String, String>> {
    move |pattern, text, replacement| {
        let re = match cache.get_or_compile(&pattern) {
            Ok(re) => re,
            Err(e) => return VmResult::Ok(Err(e)),
        };
        VmResult::Ok(Ok(rune::vm_try!(replace_tracked(
            &re,
            &text,
            &replacement,
            max_matches
        ))))
    }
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

    module
        .function("regex_replace", replace_fn(cache.clone(), 1))
        .build()?;
    module
        .function("regex_replace_all", replace_fn(cache.clone(), usize::MAX))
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
    use crate::script::errors::ScriptFailureKind;
    use serde_json::json;

    #[test]
    fn get_or_compile_returns_the_same_compiled_pattern_on_repeat_calls() {
        let cache = RegexCache::default();
        let a = cache.get_or_compile(r"\d+").unwrap();
        let b = cache.get_or_compile(r"\d+").unwrap();
        assert!(Arc::ptr_eq(&a, &b));
    }

    #[test]
    fn a_huge_pattern_is_refused_and_the_cache_is_bounded() {
        let cache = RegexCache::default();
        assert!(cache.get_or_compile(r"\w{1000}\w{1000}").is_err());
        for i in 0..MAX_CACHED + 10 {
            cache.get_or_compile(&format!("x{i}")).unwrap();
        }
        assert_eq!(cache.0.lock().unwrap().len(), MAX_CACHED);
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
        assert_eq!(
            eval(r#"regex_replace_all("(\\d+)-(\\d+)", "1-2 x 30-40", "$2-$1")?"#).unwrap(),
            json!("2-1 x 40-30")
        );
        assert_eq!(
            eval(r#"regex_replace_all("", "ab", "-")?"#).unwrap(),
            json!("-a-b-")
        );
    }

    #[test]
    fn a_replacement_past_the_memory_limit_terminates_instead_of_allocating() {
        for src in [
            // 1 MiB of input, every byte replaced by 64 bytes: 64 MiB of output.
            r#"let r = pad_end("", 64, "y"); regex_replace_all("x", pad_end("", 1048576, "x"), r)?"#,
            // 64 Ki `$0` references to a 1 KiB match: a 64 MiB expansion of a single match.
            r#"let r = regex_replace_all("y", pad_end("", 65536, "y"), "$$0")?;
               regex_replace("x+", pad_end("", 1024, "x"), r)?"#,
        ] {
            let failure = eval(src).unwrap_err();
            assert_eq!(failure.kind, ScriptFailureKind::Terminated, "{src}");
            assert!(
                failure.message.contains("memory"),
                "{src}: {}",
                failure.message
            );
        }
    }

    #[test]
    fn an_invalid_pattern_is_an_err() {
        assert_eq!(
            eval(r#"regex_is_match("(unclosed", "x").is_err()"#).unwrap(),
            json!(true)
        );
    }
}
