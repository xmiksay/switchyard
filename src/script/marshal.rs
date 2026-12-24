//! Hand-written Rune `Value` <-> `serde_json::Value` marshalling — deliberately **not** Rune's own
//! serde impls. Every script boundary (arguments in, `api()` replies, return values out, the
//! JSON/YAML stdlib and the state store) goes through these two functions, so one set of rules
//! governs them all: a fixed nesting depth, a `Timestamp` leaving as an RFC 3339 string, and a
//! named refusal for anything JSON cannot express (bytes, functions, futures, user structs).
//!
//! Rune's `Object` is a hash map, so a JSON object's key order is not preserved inside a script;
//! `serde_json::Map` (never `preserve_order`) sorts keys on the way out. That is why I7 was
//! retired with this engine (roadmap Fáze 1).

use rune::alloc::String as RString;
use rune::alloc::Vec as RVec;
use rune::alloc::prelude::TryClone;
use rune::runtime::{Object, OwnedTuple, TypeHash, TypeValue, Vec as VmVec};
use rune::{FromValue, Value};
use serde_json::{Map as JsonMap, Number, Value as Json};
use thiserror::Error;

use super::dates::{Span, Timestamp};
use super::engine::MAX_MEMORY_BYTES;

/// Recursion bound in both directions. An attacker-shaped upstream response (or a script return
/// value built to match) with unbounded nesting is a stack overflow, which is not an error either
/// direction can report — refusing past a fixed depth is.
pub const MAX_DEPTH: usize = 64;

/// Upper bound on the estimated size of one [`to_json`] result. Rune `Vec`/`Object` values are
/// reference-counted, so a script can alias one value into a DAG (`a = [a, a]` forty times) that
/// is tiny inside the VM but exponential once walked as a JSON tree — and that tree is built from
/// plain std allocations, outside Rune's memory limit and outside the instruction budget. Charging
/// every node and string byte against the script's own memory limit keeps the output no larger
/// than what the script could have allocated itself.
pub const MAX_OUTPUT_BYTES: usize = MAX_MEMORY_BYTES;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MarshalError {
    #[error("nesting exceeds the maximum depth of {MAX_DEPTH}")]
    TooDeep,
    #[error("value of type {0} is not representable as JSON")]
    UnsupportedType(String),
    #[error("value exceeds the maximum marshalled size of {MAX_OUTPUT_BYTES} bytes")]
    TooLarge,
    #[error("float value is not finite")]
    NonFiniteFloat,
    /// The script's memory limit refused an allocation while building the value.
    #[error("allocation failed: {0}")]
    Alloc(String),
}

fn alloc_err(e: impl std::fmt::Display) -> MarshalError {
    MarshalError::Alloc(e.to_string())
}

/// `serde_json::Value` -> Rune `Value`. `null` becomes `()`; an integer above `i64::MAX` becomes
/// Rune's own `u64` rather than an approximate float.
pub fn to_value(value: &Json) -> Result<Value, MarshalError> {
    to_value_depth(value, 0)
}

fn to_value_depth(value: &Json, depth: usize) -> Result<Value, MarshalError> {
    if depth > MAX_DEPTH {
        return Err(MarshalError::TooDeep);
    }
    match value {
        Json::Null => rune::to_value(()).map_err(alloc_err),
        Json::Bool(b) => rune::to_value(*b).map_err(alloc_err),
        Json::Number(n) => if let Some(i) = n.as_i64() {
            rune::to_value(i)
        } else if let Some(u) = n.as_u64() {
            rune::to_value(u)
        } else {
            rune::to_value(n.as_f64().ok_or(MarshalError::NonFiniteFloat)?)
        }
        .map_err(alloc_err),
        Json::String(s) => rune::to_value(s.as_str()).map_err(alloc_err),
        Json::Array(items) => {
            let mut vec = RVec::try_with_capacity(items.len()).map_err(alloc_err)?;
            for item in items {
                vec.try_push(to_value_depth(item, depth + 1)?)
                    .map_err(alloc_err)?;
            }
            Value::vec(vec).map_err(alloc_err)
        }
        Json::Object(map) => {
            let mut obj = Object::with_capacity(map.len()).map_err(alloc_err)?;
            for (k, v) in map {
                let key = RString::try_from(k.as_str()).map_err(alloc_err)?;
                obj.insert(key, to_value_depth(v, depth + 1)?)
                    .map_err(alloc_err)?;
            }
            rune::to_value(obj).map_err(alloc_err)
        }
    }
}

/// Rune `Value` -> `serde_json::Value`. `()` and `None` become `null`, `Some(v)` becomes `v`, a
/// tuple becomes an array and a [`Timestamp`] an RFC 3339 string; anything else JSON cannot
/// express is refused by name rather than silently stringified or dropped.
pub fn to_json(value: &Value) -> Result<Json, MarshalError> {
    let mut budget = MAX_OUTPUT_BYTES;
    to_json_depth(value, 0, &mut budget)
}

/// Deducts `cost` from the remaining output budget, refusing once it is spent.
fn charge(budget: &mut usize, cost: usize) -> Result<(), MarshalError> {
    *budget = budget.checked_sub(cost).ok_or(MarshalError::TooLarge)?;
    Ok(())
}

fn to_json_depth(value: &Value, depth: usize, budget: &mut usize) -> Result<Json, MarshalError> {
    if depth > MAX_DEPTH {
        return Err(MarshalError::TooDeep);
    }
    charge(budget, std::mem::size_of::<Json>())?;
    let unsupported = || MarshalError::UnsupportedType(value.type_info().to_string());
    match value.as_type_value().map_err(|_| unsupported())? {
        TypeValue::Unit => return Ok(Json::Null),
        TypeValue::Object(obj) => return object_to_json(&obj, depth, budget),
        TypeValue::Tuple(tuple) => return items_to_json(tuple.iter(), depth, budget),
        TypeValue::NotTypedInline(_) | TypeValue::NotTypedAnyObj(_) => {}
        _ => return Err(unsupported()),
    }

    let hash = value.type_hash();
    if hash == bool::HASH {
        return Ok(Json::Bool(from(value)?));
    }
    if hash == i64::HASH {
        return Ok(Json::Number(from::<i64>(value)?.into()));
    }
    if hash == u64::HASH {
        return Ok(Json::Number(from::<u64>(value)?.into()));
    }
    if hash == f64::HASH {
        return Number::from_f64(from(value)?)
            .map(Json::Number)
            .ok_or(MarshalError::NonFiniteFloat);
    }
    if hash == char::HASH {
        return Ok(Json::String(from::<char>(value)?.to_string()));
    }
    if hash == RString::HASH {
        let s = value.borrow_string_ref().map_err(|_| unsupported())?;
        charge(budget, s.len())?;
        return Ok(Json::String(s.to_owned()));
    }
    if hash == VmVec::HASH {
        let vec = value.borrow_ref::<VmVec>().map_err(|_| unsupported())?;
        return items_to_json(vec.iter(), depth, budget);
    }
    if hash == OwnedTuple::HASH {
        let tuple = value
            .borrow_ref::<OwnedTuple>()
            .map_err(|_| unsupported())?;
        return items_to_json(tuple.iter(), depth, budget);
    }
    if hash == <Option<Value>>::HASH {
        let option = value
            .borrow_ref::<Option<Value>>()
            .map_err(|_| unsupported())?;
        return match &*option {
            Some(inner) => to_json_depth(inner, depth + 1, budget),
            None => Ok(Json::Null),
        };
    }
    if hash == Timestamp::HASH {
        let ts = value.borrow_ref::<Timestamp>().map_err(|_| unsupported())?;
        return Ok(Json::String(ts.to_rfc3339()));
    }
    if hash == Span::HASH {
        let span = value.borrow_ref::<Span>().map_err(|_| unsupported())?;
        return Ok(Json::Number(span.inner().num_milliseconds().into()));
    }
    Err(unsupported())
}

fn from<T: FromValue>(value: &Value) -> Result<T, MarshalError> {
    let cloned = value.try_clone().map_err(alloc_err)?;
    rune::from_value::<T>(cloned)
        .map_err(|_| MarshalError::UnsupportedType(value.type_info().to_string()))
}

fn items_to_json<'a>(
    items: impl Iterator<Item = &'a Value>,
    depth: usize,
    budget: &mut usize,
) -> Result<Json, MarshalError> {
    let mut out = Vec::new();
    for item in items {
        out.push(to_json_depth(item, depth + 1, budget)?);
    }
    Ok(Json::Array(out))
}

fn object_to_json(obj: &Object, depth: usize, budget: &mut usize) -> Result<Json, MarshalError> {
    let mut out = JsonMap::new();
    for (k, v) in obj.iter() {
        charge(budget, k.len())?;
        out.insert(k.to_string(), to_json_depth(v, depth + 1, budget)?);
    }
    Ok(Json::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn round_trip(original: Json) -> Json {
        let v = to_value(&original).expect("marshals in");
        to_json(&v).expect("marshals back")
    }

    #[test]
    fn null_round_trips_to_unit_and_back() {
        assert_eq!(round_trip(Json::Null), Json::Null);
    }

    #[test]
    fn object_round_trips() {
        let original = json!({"b": 1, "a": [1, 2, "x"], "c": {"nested": true, "f": 1.5}});
        assert_eq!(round_trip(original.clone()), original);
    }

    #[test]
    fn integers_at_both_extremes_round_trip_exactly() {
        assert_eq!(round_trip(json!(i64::MAX)), json!(i64::MAX));
        assert_eq!(round_trip(json!(i64::MIN)), json!(i64::MIN));
        // Above i64::MAX: Rune's own u64, never an approximate float.
        assert_eq!(round_trip(json!(u64::MAX)), json!(u64::MAX));
    }

    #[test]
    fn depth_cap_is_enforced_on_the_way_in() {
        let mut value = json!(1);
        for _ in 0..(MAX_DEPTH + 10) {
            value = json!([value]);
        }
        assert_eq!(to_value(&value).unwrap_err(), MarshalError::TooDeep);
    }

    #[test]
    fn depth_cap_is_enforced_on_the_way_out() {
        let mut v = rune::to_value(1_i64).unwrap();
        for _ in 0..(MAX_DEPTH + 10) {
            let mut vec = RVec::new();
            vec.try_push(v).unwrap();
            v = Value::vec(vec).unwrap();
        }
        assert_eq!(to_json(&v).unwrap_err(), MarshalError::TooDeep);
    }

    #[test]
    fn a_shared_reference_dag_is_refused_before_it_is_walked_as_a_tree() {
        // 2^40 leaves as a tree, 40 small vectors in the VM.
        let mut v = rune::to_value(1_i64).unwrap();
        for _ in 0..40 {
            let mut vec = RVec::new();
            vec.try_push(v.clone()).unwrap();
            vec.try_push(v).unwrap();
            v = Value::vec(vec).unwrap();
        }
        let started = std::time::Instant::now();
        assert_eq!(to_json(&v).unwrap_err(), MarshalError::TooLarge);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn one_aliased_string_is_charged_once_per_reference() {
        let big = rune::to_value("x".repeat(MAX_OUTPUT_BYTES / 4).as_str()).unwrap();
        let mut vec = RVec::new();
        for _ in 0..8 {
            vec.try_push(big.clone()).unwrap();
        }
        let v = Value::vec(vec).unwrap();
        assert_eq!(to_json(&v).unwrap_err(), MarshalError::TooLarge);
    }

    #[test]
    fn options_unwrap_and_none_is_null() {
        let some = rune::to_value(Some(3_i64)).unwrap();
        assert_eq!(to_json(&some).unwrap(), json!(3));
        let none = rune::to_value(None::<i64>).unwrap();
        assert_eq!(to_json(&none).unwrap(), Json::Null);
    }

    #[test]
    fn bytes_are_refused_naming_the_type() {
        let bytes = rune::to_value(rune::runtime::Bytes::from_vec(RVec::new())).unwrap();
        assert!(matches!(
            to_json(&bytes).unwrap_err(),
            MarshalError::UnsupportedType(_)
        ));
    }

    #[test]
    fn timestamp_marshals_out_as_an_rfc3339_string_but_never_back_in() {
        let ts = Timestamp::from(
            chrono::DateTime::parse_from_rfc3339("2024-03-05T12:30:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
        );
        let json = to_json(&rune::to_value(ts).unwrap()).unwrap();
        assert_eq!(json, Json::String("2024-03-05T12:30:00+00:00".to_owned()));
        let back = to_value(&json).unwrap();
        assert_eq!(back.type_hash(), RString::HASH, "stays a plain string");
    }

    #[test]
    fn preserve_order_is_never_enabled() {
        // Output objects are key-sorted everywhere (packs, digests, schemas); a dependency turning
        // on serde_json's `preserve_order` would silently break that.
        assert_eq!(
            serde_json::to_string(&json!({"b": 1, "a": 2})).unwrap(),
            r#"{"a":2,"b":1}"#
        );
    }
}
