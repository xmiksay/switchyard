//! Number/text helpers filling gaps Rune's own `std` leaves (it already has `str::parse::<i64>`,
//! `f64::round`, `String::pad_*`-free formatting and the like — nothing here duplicates a name
//! in [`super::engine`]'s golden probe list).
//!
//! Anything whose output size the script controls (`pad_*`) is built with `rune::alloc`, so it
//! counts against `engine::MAX_MEMORY_BYTES` like any VM allocation.
//!
//! Every function takes script-controlled input, so each one *returns* a fallback/clamped value
//! rather than reaching a Rust panic path — `clamp`'s `min <= max` assertion and byte-offset
//! string slicing are the two an inattentive implementation would hit, both guarded below.
//! Rune cannot overload a free function on argument type, so `clamp`/`format_thousands` take a
//! `Value` and branch on integer vs float themselves.

use rune::alloc::Error as AllocErr;
use rune::runtime::{TypeHash, VmResult};
use rune::{ContextError, Module, Value};

fn parse_int_or(s: &str, fallback: i64) -> i64 {
    s.trim().parse::<i64>().unwrap_or(fallback)
}

fn parse_float_or(s: &str, fallback: f64) -> f64 {
    s.trim().parse::<f64>().unwrap_or(fallback)
}

fn round_to(x: f64, places: i64) -> f64 {
    let factor = 10f64.powi(places.clamp(0, 17) as i32);
    (x * factor).round() / factor
}

/// `i64::clamp`/`f64::clamp` both assert `min <= max` and panic otherwise — a script can pass
/// `lo`/`hi` in either order, so this sorts them first instead of trusting the caller.
fn clamp_int(x: i64, lo: i64, hi: i64) -> i64 {
    let (lo, hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };
    x.clamp(lo, hi)
}

/// As [`clamp_int`], plus `f64::clamp` also panics on a NaN bound — a NaN `x`, `lo`, or `hi`
/// passes `x` through unchanged rather than panicking.
fn clamp_float(x: f64, lo: f64, hi: f64) -> f64 {
    if x.is_nan() || lo.is_nan() || hi.is_nan() {
        return x;
    }
    let (lo, hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };
    x.clamp(lo, hi)
}

fn group_thousands(digits: &str) -> String {
    let bytes = digits.as_bytes();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(*b as char);
    }
    out
}

fn format_thousands_int(x: i64) -> String {
    let grouped = group_thousands(&x.unsigned_abs().to_string());
    if x < 0 {
        format!("-{grouped}")
    } else {
        grouped
    }
}

fn format_thousands_float(x: f64) -> String {
    if !x.is_finite() {
        return x.to_string();
    }
    let neg = x.is_sign_negative() && x != 0.0;
    let abs = x.abs();
    // `as i64` on a float saturates rather than panicking/UB (guaranteed since Rust 1.45), so an
    // out-of-i64-range magnitude still can't crash this — it just loses thousands-grouping on the
    // integer part, which is an acceptable degradation for a formatting helper.
    let int_str = group_thousands(&(abs.trunc() as i64).to_string());
    let full = format!("{abs}");
    let grouped = match full.find('.') {
        Some(dot) => format!("{int_str}{}", &full[dot..]),
        None => int_str,
    };
    if neg { format!("-{grouped}") } else { grouped }
}

fn format_precision(x: f64, places: i64) -> String {
    let places = places.clamp(0, 100) as usize;
    format!("{x:.places$}")
}

/// Builds the padded string with `rune::alloc`, reserving the whole output up front, so it is
/// charged against the run's memory limit *before* anything is written: `pad_start("x", 1 << 40,
/// "x")` ends the script with a memory termination instead of a terabyte-sized `std` allocation
/// (which aborts the process). The request is capped below `isize::MAX` so an absurd width is a
/// limit refusal rather than a capacity overflow.
fn pad(s: &str, width: i64, fill: &str, at_start: bool) -> Result<rune::alloc::String, AllocErr> {
    let fill_char = fill.chars().next().unwrap_or(' ');
    let missing = usize::try_from(width)
        .unwrap_or(0)
        .saturating_sub(s.chars().count());
    let bytes = missing
        .saturating_mul(fill_char.len_utf8())
        .saturating_add(s.len())
        .min(isize::MAX as usize / 2);
    let mut out = rune::alloc::String::try_with_capacity(bytes)?;
    if !at_start {
        out.try_push_str(s)?;
    }
    for _ in 0..missing {
        out.try_push(fill_char)?;
    }
    if at_start {
        out.try_push_str(s)?;
    }
    Ok(out)
}

/// Indexes by Unicode scalar (char) position, never byte offset — a multi-byte-UTF-8 boundary
/// can never panic this. Out-of-range or reversed indices are clamped/swapped rather than
/// rejected.
fn safe_slice(s: &str, start: i64, end: i64) -> String {
    let chars: Vec<char> = s.chars().collect();
    let len = chars.len() as i64;
    let clamp_idx = |i: i64| i.clamp(0, len) as usize;
    let (mut start, mut end) = (clamp_idx(start), clamp_idx(end));
    if start > end {
        std::mem::swap(&mut start, &mut end);
    }
    chars[start..end].iter().collect()
}

fn num(value: &Value) -> Option<Result<i64, f64>> {
    let cloned = value.clone();
    if value.type_hash() == i64::HASH {
        return rune::from_value::<i64>(cloned).ok().map(Ok);
    }
    if value.type_hash() == f64::HASH {
        return rune::from_value::<f64>(cloned).ok().map(Err);
    }
    None
}

#[rune::function(path = clamp)]
fn clamp(x: Value, lo: Value, hi: Value) -> VmResult<Value> {
    let out = match (num(&x), num(&lo), num(&hi)) {
        (Some(Ok(x)), Some(Ok(lo)), Some(Ok(hi))) => rune::to_value(clamp_int(x, lo, hi)),
        (Some(x), Some(lo), Some(hi)) => {
            let as_f = |n: Result<i64, f64>| match n {
                Ok(i) => i as f64,
                Err(f) => f,
            };
            rune::to_value(clamp_float(as_f(x), as_f(lo), as_f(hi)))
        }
        _ => return VmResult::panic("clamp: expected three numbers"),
    };
    VmResult::Ok(rune::vm_try!(out))
}

#[rune::function(path = format_thousands)]
fn format_thousands(x: Value) -> VmResult<String> {
    match num(&x) {
        Some(Ok(i)) => VmResult::Ok(format_thousands_int(i)),
        Some(Err(f)) => VmResult::Ok(format_thousands_float(f)),
        None => VmResult::panic("format_thousands: expected a number"),
    }
}

pub fn register(module: &mut Module) -> Result<(), ContextError> {
    module
        .function("parse_int_or", |s: String, fallback: i64| {
            parse_int_or(&s, fallback)
        })
        .build()?;
    module
        .function("parse_float_or", |s: String, fallback: f64| {
            parse_float_or(&s, fallback)
        })
        .build()?;
    module.function("round_to", round_to).build()?;
    module.function_meta(clamp)?;
    module.function_meta(format_thousands)?;
    module
        .function("format_precision", format_precision)
        .build()?;
    module
        .function("pad_start", |s: String, w: i64, fill: String| {
            VmResult::Ok(rune::vm_try!(pad(&s, w, &fill, true)))
        })
        .build()?;
    module
        .function("pad_end", |s: String, w: i64, fill: String| {
            VmResult::Ok(rune::vm_try!(pad(&s, w, &fill, false)))
        })
        .build()?;
    module
        .function("safe_slice", |s: String, a: i64, b: i64| {
            safe_slice(&s, a, b)
        })
        .build()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::script::engine::eval_for_test as eval;
    use crate::script::errors::ScriptFailureKind;
    use serde_json::json;

    #[test]
    fn parse_with_fallback_never_errors() {
        assert_eq!(eval(r#"parse_int_or("42", -1)"#).unwrap(), json!(42));
        assert_eq!(eval(r#"parse_int_or("nope", -1)"#).unwrap(), json!(-1));
        assert_eq!(eval(r#"parse_float_or("nope", 2.5)"#).unwrap(), json!(2.5));
    }

    #[test]
    fn round_to_n_places() {
        assert_eq!(eval("round_to(4.567, 2)").unwrap(), json!(4.57));
    }

    #[test]
    fn clamp_handles_both_numeric_types_and_reversed_bounds() {
        assert_eq!(eval("clamp(15, 0, 10)").unwrap(), json!(10));
        assert_eq!(eval("clamp(-5, 0, 10)").unwrap(), json!(0));
        assert_eq!(eval("clamp(5, 10, 0)").unwrap(), json!(5));
        assert_eq!(eval("clamp(1.5, 0.0, 1.0)").unwrap(), json!(1.0));
    }

    #[test]
    fn format_thousands_groups_digits() {
        assert_eq!(
            eval("format_thousands(1234567)").unwrap(),
            json!("1,234,567")
        );
        assert_eq!(eval("format_thousands(-1234)").unwrap(), json!("-1,234"));
        assert_eq!(
            eval("format_thousands(1234567.89)").unwrap(),
            json!("1,234,567.89")
        );
    }

    #[test]
    fn format_precision_fixes_decimal_places() {
        assert_eq!(eval("format_precision(3.14159, 2)").unwrap(), json!("3.14"));
    }

    #[test]
    fn padding_respects_width() {
        assert_eq!(eval(r#"pad_start("7", 3, "0")"#).unwrap(), json!("007"));
        assert_eq!(eval(r#"pad_end("7", 3, "0")"#).unwrap(), json!("700"));
        assert_eq!(
            eval(r#"pad_start("hello", 3, "0")"#).unwrap(),
            json!("hello")
        );
        assert_eq!(eval(r#"pad_end("é", 3, "ß")"#).unwrap(), json!("éßß"));
        assert_eq!(eval(r#"pad_start("7", -5, "0")"#).unwrap(), json!("7"));
    }

    #[test]
    fn padding_past_the_memory_limit_terminates_instead_of_allocating() {
        for src in [
            r#"pad_start("x", 1 << 40, "x")"#,
            r#"pad_end("x", 1 << 40, "x")"#,
            r#"pad_start("x", 9223372036854775807, "ß")"#,
            r#"pad_end("x", 64 * 1024 * 1024, "x")"#,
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
    fn safe_slice_clamps_and_never_panics_on_a_utf8_boundary() {
        assert_eq!(eval(r#"safe_slice("héllo", 0, 2)"#).unwrap(), json!("hé"));
        assert_eq!(
            eval(r#"safe_slice("hello", 2, 999)"#).unwrap(),
            json!("llo")
        );
        assert_eq!(eval(r#"safe_slice("hello", 4, 1)"#).unwrap(), json!("ell"));
    }
}
