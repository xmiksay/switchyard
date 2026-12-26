//! Schedules' cron expressions (roadmap Fáze 3, R3/T6): five fields (no seconds, no year) evaluated
//! in an IANA time zone, DST included (`croner` + `chrono-tz`).

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use croner::Cron;
use croner::parser::{CronParser, Seconds, Year};

/// The time zone named `name` (`Europe/Prague`, `UTC`).
pub fn zone(name: &str) -> Result<Tz, String> {
    name.parse::<Tz>()
        .map_err(|_| format!("{name:?} is not an IANA time zone"))
}

/// A five-field expression.
pub fn parse(expr: &str) -> Result<Cron, String> {
    CronParser::builder()
        .seconds(Seconds::Disallowed)
        .year(Year::Disallowed)
        .build()
        .parse(expr)
        .map_err(|e| format!("cron {expr:?}: {e}"))
}

/// The first due time strictly after `after`, or `None` when there is none.
pub fn next_after(cron: &Cron, zone: Tz, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
    cron.find_next_occurrence(&after.with_timezone(&zone), false)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// The next `n` due times after `after` (the UI's preview).
pub fn preview(
    expr: &str,
    zone_name: &str,
    after: DateTime<Utc>,
    n: usize,
) -> Result<Vec<DateTime<Utc>>, String> {
    let (cron, zone) = (parse(expr)?, zone(zone_name)?);
    let mut out = Vec::with_capacity(n);
    let mut at = after;
    while out.len() < n {
        let Some(next) = next_after(&cron, zone, at) else {
            break;
        };
        out.push(next);
        at = next;
    }
    Ok(out)
}

/// The expression and the zone, checked; every problem as a message.
pub fn validate(expr: &str, zone_name: &str) -> Vec<String> {
    let mut errors = Vec::new();
    if let Err(e) = parse(expr) {
        errors.push(e);
    }
    if let Err(e) = zone(zone_name) {
        errors.push(e);
    }
    errors
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn utc(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, h, min, 0)
            .single()
            .expect("a time")
    }

    #[test]
    fn five_fields_only() {
        assert!(parse("*/5 * * * *").is_ok());
        assert!(parse("0 */5 * * * *").is_err());
        assert!(parse("* * *").is_err());
        assert!(validate("0 9 * * 1-5", "Europe/Prague").is_empty());
        assert_eq!(validate("0 9 * * *", "Mars/Olympus").len(), 1);
    }

    #[test]
    fn next_is_strictly_after() {
        let cron = parse("0 * * * *").unwrap();
        let t = utc(2026, 1, 1, 10, 0);
        assert_eq!(next_after(&cron, Tz::UTC, t), Some(utc(2026, 1, 1, 11, 0)));
    }

    #[test]
    fn prague_follows_daylight_saving() {
        // 09:00 Prague is 08:00 UTC in winter and 07:00 UTC in summer; DST starts 2026-03-29.
        let cron = parse("0 9 * * *").unwrap();
        let tz = zone("Europe/Prague").unwrap();
        assert_eq!(
            next_after(&cron, tz, utc(2026, 3, 28, 12, 0)),
            Some(utc(2026, 3, 29, 7, 0))
        );
        assert_eq!(
            next_after(&cron, tz, utc(2026, 3, 27, 12, 0)),
            Some(utc(2026, 3, 28, 8, 0))
        );
        // 02:30 does not exist on the spring-forward day: that day has no firing at 02:30 local
        // wall time — croner moves past the gap rather than firing twice or never again.
        let gap = parse("30 2 * * *").unwrap();
        let after = next_after(&gap, tz, utc(2026, 3, 28, 12, 0)).unwrap();
        assert!(after > utc(2026, 3, 28, 12, 0));
    }

    #[test]
    fn preview_lists_consecutive_times() {
        let times = preview("*/15 * * * *", "UTC", utc(2026, 1, 1, 10, 7), 3).unwrap();
        assert_eq!(
            times,
            vec![
                utc(2026, 1, 1, 10, 15),
                utc(2026, 1, 1, 10, 30),
                utc(2026, 1, 1, 10, 45)
            ]
        );
    }
}
