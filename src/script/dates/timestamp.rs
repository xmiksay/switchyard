//! `Timestamp` — a script-visible instant wrapping `chrono::DateTime<Utc>`, not an RFC 3339 string
//! passed around by convention. Parsing, formatting, component access, arithmetic against
//! [`super::Span`], comparison and range checks all live here.
//!
//! Parsing is fallible input handling, so it returns a Rune `Result` (`parse_timestamp(s)?`);
//! arithmetic overflow is a VM error, as it is for integers.

use chrono::format::{Item, StrftimeItems};
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, Timelike, Utc};
use rune::runtime::{TypeHash, VmResult};
use rune::{Any, ContextError, Module, Value};

use super::span::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Any)]
pub struct Timestamp(DateTime<Utc>);

impl Timestamp {
    pub fn inner(self) -> DateTime<Utc> {
        self.0
    }

    pub fn to_rfc3339(self) -> String {
        self.0.to_rfc3339()
    }
}

impl From<DateTime<Utc>> for Timestamp {
    fn from(dt: DateTime<Utc>) -> Self {
        Self(dt)
    }
}

/// `chrono`'s `Display` for a format with an unknown specifier returns `fmt::Error`, which
/// `ToString` turns into a panic — so a script-authored format string is validated first.
fn valid_strftime(fmt: &str) -> bool {
    !StrftimeItems::new(fmt).any(|item| item == Item::Error)
}

/// Tries a full date+time, an offset-aware date+time (normalized to UTC), then a date-only match
/// at midnight UTC. None of these `parse_from_str` paths panic on a bad format string.
fn parse_with_format(s: &str, fmt: &str) -> Option<DateTime<Utc>> {
    if let Ok(ndt) = NaiveDateTime::parse_from_str(s, fmt) {
        return Some(ndt.and_utc());
    }
    if let Ok(dt) = DateTime::parse_from_str(s, fmt) {
        return Some(dt.with_timezone(&Utc));
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, fmt) {
        return d.and_hms_opt(0, 0, 0).map(|ndt| ndt.and_utc());
    }
    None
}

#[rune::function]
fn parse_timestamp(s: &str) -> Result<Timestamp, String> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| Timestamp(dt.with_timezone(&Utc)))
        .map_err(|e| format!("parse_timestamp: {s:?} is not RFC 3339: {e}"))
}

#[rune::function]
fn parse_date(s: &str, fmt: &str) -> Result<Timestamp, String> {
    parse_with_format(s, fmt)
        .map(Timestamp)
        .ok_or_else(|| format!("parse_date: {s:?} does not match format {fmt:?}"))
}

#[rune::function]
fn is_valid_timestamp(s: &str) -> bool {
    DateTime::parse_from_rfc3339(s).is_ok()
}

#[rune::function]
fn is_valid_date(s: &str, fmt: &str) -> bool {
    parse_with_format(s, fmt).is_some()
}

#[rune::function(instance)]
fn to_rfc3339(this: &Timestamp) -> String {
    this.to_rfc3339()
}

#[rune::function(instance)]
fn format(this: &Timestamp, fmt: &str) -> Result<String, String> {
    if !valid_strftime(fmt) {
        return Err(format!("format: invalid format string {fmt:?}"));
    }
    Ok(this.0.format(fmt).to_string())
}

#[rune::function(instance)]
fn year(this: &Timestamp) -> i64 {
    i64::from(this.0.year())
}

#[rune::function(instance)]
fn month(this: &Timestamp) -> i64 {
    i64::from(this.0.month())
}

#[rune::function(instance)]
fn day(this: &Timestamp) -> i64 {
    i64::from(this.0.day())
}

#[rune::function(instance)]
fn hour(this: &Timestamp) -> i64 {
    i64::from(this.0.hour())
}

#[rune::function(instance)]
fn minute(this: &Timestamp) -> i64 {
    i64::from(this.0.minute())
}

#[rune::function(instance)]
fn second(this: &Timestamp) -> i64 {
    i64::from(this.0.second())
}

#[rune::function(instance)]
fn weekday(this: &Timestamp) -> String {
    this.0.weekday().to_string()
}

#[rune::function(instance)]
fn unix_seconds(this: &Timestamp) -> i64 {
    this.0.timestamp()
}

#[rune::function(instance)]
fn is_between(this: &Timestamp, start: &Timestamp, end: &Timestamp) -> bool {
    this.0 >= start.0 && this.0 <= end.0
}

#[rune::function(instance, protocol = PARTIAL_EQ)]
fn partial_eq(this: &Timestamp, rhs: &Timestamp) -> bool {
    this == rhs
}

#[rune::function(instance, protocol = PARTIAL_CMP)]
fn partial_cmp(this: &Timestamp, rhs: &Timestamp) -> Option<std::cmp::Ordering> {
    Some(this.cmp(rhs))
}

#[rune::function(instance, protocol = ADD)]
fn add(this: &Timestamp, span: &Span) -> VmResult<Timestamp> {
    match this.0.checked_add_signed(span.inner()) {
        Some(dt) => VmResult::Ok(Timestamp(dt)),
        None => VmResult::panic("timestamp + span overflowed"),
    }
}

/// `Timestamp - Span` is a `Timestamp`, `Timestamp - Timestamp` a `Span`. Rune dispatches a
/// protocol on the left operand's type only, so the right operand is told apart here.
#[rune::function(instance, protocol = SUB)]
fn sub(this: &Timestamp, rhs: Value) -> VmResult<Value> {
    if rhs.type_hash() == Timestamp::HASH {
        let other = rune::vm_try!(rhs.borrow_ref::<Timestamp>());
        let span = Span::from(this.0.signed_duration_since(other.0));
        return VmResult::Ok(rune::vm_try!(rune::to_value(span)));
    }
    let span = rune::vm_try!(rhs.borrow_ref::<Span>());
    match this.0.checked_sub_signed(span.inner()) {
        Some(dt) => VmResult::Ok(rune::vm_try!(rune::to_value(Timestamp(dt)))),
        None => VmResult::panic("timestamp - span overflowed"),
    }
}

pub fn register(module: &mut Module) -> Result<(), ContextError> {
    module.ty::<Timestamp>()?;
    module.function_meta(parse_timestamp)?;
    module.function_meta(parse_date)?;
    module.function_meta(is_valid_timestamp)?;
    module.function_meta(is_valid_date)?;
    module.function_meta(to_rfc3339)?;
    module.function_meta(format)?;
    module.function_meta(year)?;
    module.function_meta(month)?;
    module.function_meta(day)?;
    module.function_meta(hour)?;
    module.function_meta(minute)?;
    module.function_meta(second)?;
    module.function_meta(weekday)?;
    module.function_meta(unix_seconds)?;
    module.function_meta(is_between)?;
    module.function_meta(partial_eq)?;
    module.function_meta(partial_cmp)?;
    module.function_meta(add)?;
    module.function_meta(sub)?;
    Ok(())
}
