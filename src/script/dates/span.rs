//! `Span` — a script-visible duration wrapping `chrono::TimeDelta`. Constructed by the free
//! functions below, never a bare integer of milliseconds, so `ts + days(1)` reads the way it is
//! meant to.
//!
//! Every constructor and every `+`/`-` goes through `chrono`'s `try_*`/`checked_*` API rather than
//! the panicking `TimeDelta::days`/`Add`/`Sub` impls — an overflowing, script-authored `i64` stops
//! the script with a VM error, never a Rust panic.

use chrono::TimeDelta;
use rune::runtime::VmResult;
use rune::{Any, ContextError, Module};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Any)]
pub struct Span(TimeDelta);

impl Span {
    pub fn inner(self) -> TimeDelta {
        self.0
    }
}

impl From<TimeDelta> for Span {
    fn from(td: TimeDelta) -> Self {
        Self(td)
    }
}

fn construct(unit: &str, n: i64, f: impl FnOnce(i64) -> Option<TimeDelta>) -> VmResult<Span> {
    match f(n) {
        Some(td) => VmResult::Ok(Span(td)),
        None => VmResult::panic(format!("{unit}({n}): out of range for a Span")),
    }
}

#[rune::function]
fn days(n: i64) -> VmResult<Span> {
    construct("days", n, TimeDelta::try_days)
}

#[rune::function]
fn hours(n: i64) -> VmResult<Span> {
    construct("hours", n, TimeDelta::try_hours)
}

#[rune::function]
fn minutes(n: i64) -> VmResult<Span> {
    construct("minutes", n, TimeDelta::try_minutes)
}

#[rune::function]
fn seconds(n: i64) -> VmResult<Span> {
    construct("seconds", n, TimeDelta::try_seconds)
}

#[rune::function]
fn millis(n: i64) -> VmResult<Span> {
    construct("millis", n, TimeDelta::try_milliseconds)
}

#[rune::function(instance)]
fn whole_days(this: &Span) -> i64 {
    this.0.num_days()
}

#[rune::function(instance)]
fn whole_hours(this: &Span) -> i64 {
    this.0.num_hours()
}

#[rune::function(instance)]
fn whole_minutes(this: &Span) -> i64 {
    this.0.num_minutes()
}

#[rune::function(instance)]
fn whole_seconds(this: &Span) -> i64 {
    this.0.num_seconds()
}

#[rune::function(instance)]
fn whole_millis(this: &Span) -> i64 {
    this.0.num_milliseconds()
}

#[rune::function(instance, protocol = ADD)]
fn add(this: &Span, rhs: &Span) -> VmResult<Span> {
    match this.0.checked_add(&rhs.0) {
        Some(td) => VmResult::Ok(Span(td)),
        None => VmResult::panic("span addition overflowed"),
    }
}

#[rune::function(instance, protocol = SUB)]
fn sub(this: &Span, rhs: &Span) -> VmResult<Span> {
    match this.0.checked_sub(&rhs.0) {
        Some(td) => VmResult::Ok(Span(td)),
        None => VmResult::panic("span subtraction overflowed"),
    }
}

#[rune::function(instance, protocol = PARTIAL_EQ)]
fn partial_eq(this: &Span, rhs: &Span) -> bool {
    this == rhs
}

#[rune::function(instance, protocol = PARTIAL_CMP)]
fn partial_cmp(this: &Span, rhs: &Span) -> Option<std::cmp::Ordering> {
    Some(this.0.cmp(&rhs.0))
}

/// Registers `Span`, its constructors, accessors, arithmetic and comparisons. `Timestamp <-> Span`
/// arithmetic lives in `super::timestamp`, the module that depends on both types.
pub fn register(module: &mut Module) -> Result<(), ContextError> {
    module.ty::<Span>()?;
    module.function_meta(days)?;
    module.function_meta(hours)?;
    module.function_meta(minutes)?;
    module.function_meta(seconds)?;
    module.function_meta(millis)?;
    module.function_meta(whole_days)?;
    module.function_meta(whole_hours)?;
    module.function_meta(whole_minutes)?;
    module.function_meta(whole_seconds)?;
    module.function_meta(whole_millis)?;
    module.function_meta(add)?;
    module.function_meta(sub)?;
    module.function_meta(partial_eq)?;
    module.function_meta(partial_cmp)?;
    Ok(())
}
