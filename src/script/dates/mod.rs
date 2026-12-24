//! Real timestamp/duration types for scripts, plus the one contrast this module exists to make
//! impossible to miss: `execution_start()` vs `now()`.
//!
//! **`execution_start()`** returns a single instant captured once, at the top of the run
//! (`BudgetMeter::new`) — constant across every call within that run, so a script that derives
//! its time from it is reproducible from the audit log.
//!
//! **`now()`** is the real, moving wall clock — the deliberate escape hatch. Using it forfeits
//! reproducibility; `execution_start()` is almost always what a script author wants.

mod span;
mod timestamp;

#[cfg(test)]
mod tests;

pub use span::Span;
pub use timestamp::Timestamp;

use chrono::{DateTime, Utc};
use rune::{ContextError, Module};

/// Registers `Timestamp`/`Span`, their methods/operators, and the two clock functions.
/// `execution_start` is this run's frozen instant, captured by `BudgetMeter::new`.
pub fn register(module: &mut Module, execution_start: DateTime<Utc>) -> Result<(), ContextError> {
    timestamp::register(module)?;
    span::register(module)?;

    let start = Timestamp::from(execution_start);
    module.function("execution_start", move || start).build()?;
    module
        .function("now", || Timestamp::from(Utc::now()))
        .build()?;
    Ok(())
}
