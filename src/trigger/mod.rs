//! Triggers (roadmap Fáze 3): hooks and schedules start an approved script on their own — no
//! person calls them. This module holds what is decided without a server: verifying a delivery
//! ([`verify`]), what is kept of it and what `event()` returns ([`delivery`]), cron times
//! ([`cron`]) and the static check of a trigger over its script's package plan ([`check`],
//! [`recheck`] against the database). The intake, dispatcher and scheduler live in
//! `server::triggers`.

pub mod check;
pub mod cron;
pub mod delivery;
pub mod recheck;
pub mod verify;

pub use recheck::{Acting, Unchecked, checked_plan, problems, recheck_all};

/// Retries of a hook delivery whose run failed before its first write (T7): after the 1st,
/// 2nd, … attempt.
pub const RETRY_BACKOFF_SECS: [i64; 4] = [30, 120, 600, 1800];

/// A schedule due longer ago than this when the scheduler sees it was missed (the server was
/// down), not merely late: it is recorded `missed` and not run (no catch-up, T6).
pub const MISSED_GRACE_SECS: i64 = 60;
