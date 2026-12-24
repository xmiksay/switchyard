//! I6's dynamic half: `BudgetMeter` is built once per run, from the plan's already-folded
//! [`Budgets`] (folding itself is `resolve::budgets`'/`Budgets::fold`'s job, done before an
//! executor exists), and enforced here by atomic counters plus a deadline. The script never sees
//! this type — only `runtime::dispatch`/`runtime::partial` touch it.
//!
//! Three mechanics the plan is explicit about and this module must not "improve":
//! - **Call reservation is whole-batch, all-or-nothing** ([`BudgetMeter::reserve_calls`]).
//!   Partial admission would make *which* calls ran depend on interleaving.
//! - **The per-call byte cap is computed once per batch** ([`BudgetMeter::batch_byte_cap`]), and
//!   totals are committed **in index order** after the batch completes
//!   ([`BudgetMeter::commit_bytes_in_order`]) — never as each call happens to finish, or two
//!   concurrent calls would race for the remaining budget and *which one* trips would depend on
//!   timing.
//! - **A wall-clock timeout is a terminal budget trip, never a per-item error** — this module
//!   only exposes [`BudgetMeter::remaining_time`], which errors once the deadline has passed;
//!   turning a per-item `CallError::Timeout` into the same [`BudgetTrip`] is `runtime::dispatch`'s
//!   job, so every timeout — whether the meter's own deadline or a single slow upstream — collapses
//!   onto this one terminal path.
//!
//! No retries live here or anywhere else in `runtime`: a retry would make the upstream call count
//! timing-dependent, which is exactly what a fixed, pre-reserved budget is supposed to prevent.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use thiserror::Error;

use crate::model::Budgets;

/// Which axis of [`Budgets`] a trip occurred on. `Serialize` so a trip can be named verbatim in
/// a run's `errors` column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetAxis {
    Calls,
    Bytes,
    WallClock,
    Pages,
}

impl BudgetAxis {
    /// The same spelling `Serialize` produces, for the places that need it as a plain string —
    /// a script-visible error object, a log field. Kept beside the derive so the two cannot
    /// drift apart.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Calls => "calls",
            Self::Bytes => "bytes",
            Self::WallClock => "wall_clock",
            Self::Pages => "pages",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error, Serialize)]
#[error("budget exceeded: {axis:?}")]
pub struct BudgetTrip {
    pub axis: BudgetAxis,
}

/// A snapshot of a meter's ceilings and usage at the moment a run finished — persisted verbatim
/// into `runs.budget_snapshot`.
pub fn snapshot_json(meter: &BudgetMeter) -> Value {
    json!({
        "max_calls": meter.max_calls,
        "max_bytes": meter.max_bytes,
        "max_pages": meter.max_pages,
        "wall_clock_ms": meter.wall_clock_ms,
        "calls_used": meter.calls_used.load(Ordering::SeqCst),
        "bytes_used": meter.bytes_used.load(Ordering::SeqCst),
        "pages_used": meter.pages_used.load(Ordering::SeqCst),
    })
}

/// Atomic call/byte/page counters plus a deadline, built in `Executor::run` from the plan's
/// folded [`Budgets`] **before any engine or client exists** (the plan brief's wording) — the
/// script never gets a handle to this type, only `dispatch`/`partial` do.
pub struct BudgetMeter {
    max_calls: Option<u32>,
    max_bytes: Option<u64>,
    max_pages: Option<u32>,
    wall_clock_ms: Option<u64>,
    calls_used: AtomicU32,
    bytes_used: AtomicU64,
    pages_used: AtomicU32,
    deadline: Option<Instant>,
    /// Wall-clock "run start", captured here rather than threaded in as a parameter: every
    /// caller of `new` already builds this a few CPU cycles after its own `Instant::now()`
    /// (`Executor::run`'s `started`, mirrored in `cli::script`/`server::api::test_run`), so
    /// stamping it here needs no signature change and no new caller-side plumbing. This is the
    /// source of truth `script::dates::execution_start()` reads (via `script::run_script`
    /// threading it into `engine::build_engine`) — a single instant constant across every call
    /// within one run, which is what makes a script that derives its time from it reproducible.
    execution_start: DateTime<Utc>,
}

impl BudgetMeter {
    pub fn new(budgets: Budgets) -> Self {
        let deadline = budgets.wall_clock.map(|d| Instant::now() + d);
        Self {
            max_calls: budgets.max_calls,
            max_bytes: budgets.max_bytes,
            max_pages: budgets.max_pages,
            wall_clock_ms: budgets.wall_clock.map(|d| d.as_millis() as u64),
            calls_used: AtomicU32::new(0),
            bytes_used: AtomicU64::new(0),
            pages_used: AtomicU32::new(0),
            deadline,
            execution_start: Utc::now(),
        }
    }

    /// The instant this meter was constructed, i.e. this run's "start" — see the field's own doc
    /// comment for why this (rather than a constructor parameter) is the source of truth.
    pub fn execution_start(&self) -> DateTime<Utc> {
        self.execution_start
    }

    /// Whether the wall-clock deadline has already passed. Checked before every reservation so a
    /// timed-out run can't admit one more call or page just because nothing else noticed yet.
    pub fn deadline_passed(&self) -> bool {
        self.deadline.is_some_and(|dl| Instant::now() >= dl)
    }

    /// Time left before the run's wall-clock budget trips, or `None` when the run has no
    /// wall-clock opinion at all (the caller then falls back to a per-call/service default).
    pub fn remaining_time(&self) -> Result<Option<Duration>, BudgetTrip> {
        match self.deadline {
            None => Ok(None),
            Some(dl) => {
                let now = Instant::now();
                if now >= dl {
                    Err(BudgetTrip {
                        axis: BudgetAxis::WallClock,
                    })
                } else {
                    Ok(Some(dl - now))
                }
            }
        }
    }

    /// Reserves `n` calls for one batch — whole-batch, all-or-nothing (see module docs): either
    /// every one of the `n` calls is admitted, or none are, and the counter is left untouched on
    /// failure. A `compare_exchange` retry loop rather than `fetch_add`-then-check, because the
    /// latter would need to roll a failed over-admission back — this never admits past the
    /// ceiling in the first place.
    pub fn reserve_calls(&self, n: u32) -> Result<(), BudgetTrip> {
        if self.deadline_passed() {
            return Err(BudgetTrip {
                axis: BudgetAxis::WallClock,
            });
        }
        let trip = BudgetTrip {
            axis: BudgetAxis::Calls,
        };
        let Some(max) = self.max_calls else {
            self.calls_used.fetch_add(n, Ordering::SeqCst);
            return Ok(());
        };
        let mut current = self.calls_used.load(Ordering::SeqCst);
        loop {
            let next = current.checked_add(n).ok_or(trip)?;
            if next > max {
                return Err(trip);
            }
            match self.calls_used.compare_exchange(
                current,
                next,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return Ok(()),
                Err(observed) => current = observed,
            }
        }
    }

    /// The per-call response byte cap for a batch, computed **once** (see module docs) from
    /// whatever's left of the run's byte budget right now, floored against `per_call_ceiling`
    /// (the api_call/service's own static cap, unrelated to the run budget). Every call in the
    /// batch is sent with this same value, so no single call's transfer can consume more than
    /// "what might still be left" — the batch-level commit afterwards is what actually charges it.
    pub fn batch_byte_cap(&self, per_call_ceiling: u64) -> u64 {
        match self.max_bytes {
            None => per_call_ceiling,
            Some(max) => {
                let used = self.bytes_used.load(Ordering::SeqCst);
                max.saturating_sub(used).min(per_call_ceiling)
            }
        }
    }

    /// Commits observed byte counts **in index order**, never completion order — the mechanism
    /// that makes byte-budget attribution deterministic regardless of which concurrent call in
    /// the batch happened to finish first. Returns the first input index whose commit would push
    /// the running total over the budget, if any; every index at or after that point is left
    /// uncommitted (the bytes were still fetched over the wire — the batch already ran — but the
    /// budget stops counting there, and the caller treats that index onward as a budget trip).
    pub fn commit_bytes_in_order(&self, ordered: &[(usize, u64)]) -> Option<usize> {
        let Some(max) = self.max_bytes else {
            let total: u64 = ordered.iter().map(|(_, b)| *b).sum();
            self.bytes_used.fetch_add(total, Ordering::SeqCst);
            return None;
        };
        let mut used = self.bytes_used.load(Ordering::SeqCst);
        let mut committed = 0u64;
        let mut trip_at = None;
        for &(index, bytes) in ordered {
            let candidate = used.saturating_add(bytes);
            if candidate > max {
                trip_at = Some(index);
                break;
            }
            used = candidate;
            committed += bytes;
        }
        if committed > 0 {
            self.bytes_used.fetch_add(committed, Ordering::SeqCst);
        }
        trip_at
    }

    /// The page cap for a batch's own `http::paginate` calls, computed once per batch exactly
    /// like [`Self::batch_byte_cap`] — every call in the batch shares this same ceiling.
    pub fn batch_page_cap(&self) -> u32 {
        match self.max_pages {
            None => u32::MAX,
            Some(max) => max.saturating_sub(self.pages_used.load(Ordering::SeqCst)),
        }
    }

    /// Commits observed page counts in index order, mirroring [`Self::commit_bytes_in_order`]
    /// exactly (same race the plan calls out, same fix).
    pub fn commit_pages_in_order(&self, ordered: &[(usize, u32)]) -> Option<usize> {
        let Some(max) = self.max_pages else {
            let total: u32 = ordered.iter().map(|(_, p)| *p).sum();
            self.pages_used.fetch_add(total, Ordering::SeqCst);
            return None;
        };
        let mut used = self.pages_used.load(Ordering::SeqCst);
        let mut committed = 0u32;
        let mut trip_at = None;
        for &(index, pages) in ordered {
            let candidate = used.saturating_add(pages);
            if candidate > max {
                trip_at = Some(index);
                break;
            }
            used = candidate;
            committed += pages;
        }
        if committed > 0 {
            self.pages_used.fetch_add(committed, Ordering::SeqCst);
        }
        trip_at
    }

    pub fn calls_made(&self) -> u32 {
        self.calls_used.load(Ordering::SeqCst)
    }

    pub fn bytes_in(&self) -> u64 {
        self.bytes_used.load(Ordering::SeqCst)
    }

    pub fn pages_fetched(&self) -> u32 {
        self.pages_used.load(Ordering::SeqCst)
    }

    /// What this meter has counted so far.
    pub fn usage(&self) -> Usage {
        Usage {
            calls: self.calls_made(),
            bytes: self.bytes_in(),
            pages: self.pages_fetched(),
        }
    }

    /// What is left of the calls, bytes and pages, as budgets a child run folds into its own
    /// (`endpoint()`). Wall clock is not here: a child's deadline is already its parent's.
    pub fn remaining(&self) -> Budgets {
        Budgets {
            max_calls: self.max_calls.map(|m| m.saturating_sub(self.calls_made())),
            max_bytes: self.max_bytes.map(|m| m.saturating_sub(self.bytes_in())),
            max_pages: self
                .max_pages
                .map(|m| m.saturating_sub(self.pages_fetched())),
            wall_clock: None,
            max_concurrency: None,
        }
    }

    /// Charges a finished child run's usage. Unlike a reservation it always commits — the calls
    /// already happened and the meter must show them — and names the first axis now over its
    /// ceiling. A child bounded by [`Self::remaining`] trips only when something else ran
    /// concurrently on this meter.
    pub fn charge(&self, usage: Usage) -> Option<BudgetAxis> {
        let calls = self.calls_used.fetch_add(usage.calls, Ordering::SeqCst) + usage.calls;
        let bytes = self.bytes_used.fetch_add(usage.bytes, Ordering::SeqCst) + usage.bytes;
        let pages = self.pages_used.fetch_add(usage.pages, Ordering::SeqCst) + usage.pages;
        if self.max_calls.is_some_and(|m| calls > m) {
            Some(BudgetAxis::Calls)
        } else if self.max_bytes.is_some_and(|m| bytes > m) {
            Some(BudgetAxis::Bytes)
        } else if self.max_pages.is_some_and(|m| pages > m) {
            Some(BudgetAxis::Pages)
        } else {
            None
        }
    }
}

/// A run's counted calls, response bytes and pages — what a child run charges its parent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub calls: u32,
    pub bytes: u64,
    pub pages: u32,
}

#[cfg(test)]
#[path = "budget_tests.rs"]
mod tests;
