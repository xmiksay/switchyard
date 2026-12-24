use serde_json::json;

use crate::script::engine::eval_for_test as eval;

#[test]
fn execution_start_is_constant_within_one_run() {
    assert_eq!(
        eval("execution_start() == execution_start()").unwrap(),
        json!(true)
    );
    // `now()` merely has to resolve; its moving-clock behaviour is not raced here.
    assert!(eval("now()").is_ok());
}

#[test]
fn span_constructors_accessors_and_arithmetic() {
    assert_eq!(eval("days(2).whole_hours()").unwrap(), json!(48));
    assert_eq!(eval("hours(3).whole_minutes()").unwrap(), json!(180));
    assert_eq!(
        eval("(hours(1) + minutes(30)).whole_minutes()").unwrap(),
        json!(90)
    );
    assert_eq!(
        eval("(hours(2) - minutes(15)).whole_minutes()").unwrap(),
        json!(105)
    );
    assert_eq!(eval("hours(1) < days(1)").unwrap(), json!(true));
}

#[test]
fn an_out_of_range_span_stops_the_script_rather_than_panicking() {
    assert!(eval(&format!("millis({})", i64::MIN)).is_err());
}

#[test]
fn rfc3339_round_trips_and_returns_as_a_string() {
    assert_eq!(
        eval(r#"parse_timestamp("2024-03-05T12:30:00Z")?"#).unwrap(),
        json!("2024-03-05T12:30:00+00:00")
    );
}

#[test]
fn parse_date_with_a_strftime_format() {
    assert_eq!(
        eval(r#"let t = parse_date("05/03/2024", "%d/%m/%Y")?; [t.year(), t.month(), t.day()]"#)
            .unwrap(),
        json!([2024, 3, 5])
    );
}

#[test]
fn parse_failures_are_errs_naming_the_input() {
    let v = eval(r#"match parse_date("nope", "%Y-%m-%d") { Ok(_) => "ok", Err(e) => e }"#).unwrap();
    assert!(v.as_str().unwrap().contains("nope"));
}

#[test]
fn validation_returns_false_instead_of_erroring() {
    assert_eq!(
        eval(r#"[is_valid_timestamp("x"), is_valid_date("x", "%Y-%m-%d"), is_valid_date("2024-03-05", "%Y-%m-%d")]"#)
            .unwrap(),
        json!([false, false, true])
    );
}

#[test]
fn components_and_weekday_are_readable() {
    let src = r#"let t = parse_timestamp("2024-03-05T08:09:10Z")?;
        [t.year(), t.month(), t.day(), t.hour(), t.minute(), t.second(), t.weekday(), t.unix_seconds()]"#;
    assert_eq!(
        eval(src).unwrap(),
        json!([2024, 3, 5, 8, 9, 10, "Tue", 1_709_626_150])
    );
}

#[test]
fn arithmetic_with_span_and_between_two_timestamps() {
    let src = r#"
        let t = parse_timestamp("2024-01-01T00:00:00Z")?;
        let later = t + days(1);
        let back = later - hours(24);
        [(later - t).whole_hours(), back == t]
    "#;
    assert_eq!(eval(src).unwrap(), json!([24, true]));
}

#[test]
fn comparisons_and_is_between() {
    let src = r#"
        let a = parse_timestamp("2024-01-01T00:00:00Z")?;
        let b = parse_timestamp("2024-06-01T00:00:00Z")?;
        let c = parse_timestamp("2024-12-01T00:00:00Z")?;
        [a < b, b <= c, c > a, a != b, b.is_between(a, c), a.is_between(b, c)]
    "#;
    assert_eq!(
        eval(src).unwrap(),
        json!([true, true, true, true, true, false])
    );
}

#[test]
fn an_invalid_format_string_is_an_err_not_a_panic() {
    assert_eq!(
        eval(r#"parse_timestamp("2024-01-01T00:00:00Z")?.format("%Q").is_err()"#).unwrap(),
        json!(true)
    );
}
