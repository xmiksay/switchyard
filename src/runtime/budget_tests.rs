//! Unit tests for [`super::BudgetMeter`].

use super::*;

fn budgets(max_calls: Option<u32>, max_bytes: Option<u64>, max_pages: Option<u32>) -> Budgets {
    Budgets {
        max_calls,
        max_bytes,
        wall_clock: None,
        max_pages,
        max_concurrency: None,
    }
}

#[test]
fn call_reservation_is_all_or_nothing() {
    let meter = BudgetMeter::new(budgets(Some(5), None, None));
    assert!(meter.reserve_calls(3).is_ok());
    // Only 2 remain; a batch of 3 must be refused *entirely*, not admit 2 of them.
    let err = meter.reserve_calls(3).unwrap_err();
    assert_eq!(err.axis, BudgetAxis::Calls);
    assert_eq!(
        meter.calls_made(),
        3,
        "the failed reservation must not partially commit"
    );
}

#[test]
fn call_reservation_exactly_at_the_ceiling_succeeds() {
    let meter = BudgetMeter::new(budgets(Some(5), None, None));
    assert!(meter.reserve_calls(5).is_ok());
    assert!(meter.reserve_calls(1).is_err());
}

#[test]
fn unbounded_calls_never_trip() {
    let meter = BudgetMeter::new(budgets(None, None, None));
    assert!(meter.reserve_calls(1_000_000).is_ok());
}

#[test]
fn byte_commit_is_deterministic_regardless_of_input_order_passed_in() {
    // The whole point of committing "in index order": build the (index, bytes) pairs sorted
    // by index however completion happened to land, and the trip point never depends on that.
    let meter_a = BudgetMeter::new(budgets(None, Some(1000), None));
    let ordered_by_index = [(0, 700u64), (1, 500)];
    assert_eq!(meter_a.commit_bytes_in_order(&ordered_by_index), Some(1));

    let meter_b = BudgetMeter::new(budgets(None, Some(1000), None));
    // Same logical batch, fed in the same index order (as the caller must always do) even
    // though item 1 "finished" first in some hypothetical completion race — the point is the
    // caller never gets to pass completion order in here at all.
    assert_eq!(meter_b.commit_bytes_in_order(&ordered_by_index), Some(1));
}

#[test]
fn byte_commit_charges_everything_before_the_trip_point() {
    let meter = BudgetMeter::new(budgets(None, Some(1000), None));
    assert_eq!(
        meter.commit_bytes_in_order(&[(0, 300), (1, 300), (2, 500)]),
        Some(2)
    );
    assert_eq!(
        meter.bytes_in(),
        600,
        "only the pre-trip items were committed"
    );
}

#[test]
fn byte_commit_within_budget_trips_nothing() {
    let meter = BudgetMeter::new(budgets(None, Some(1000), None));
    assert_eq!(meter.commit_bytes_in_order(&[(0, 400), (1, 400)]), None);
    assert_eq!(meter.bytes_in(), 800);
}

#[test]
fn batch_byte_cap_is_floored_by_remaining_budget() {
    let meter = BudgetMeter::new(budgets(None, Some(1000), None));
    assert_eq!(meter.commit_bytes_in_order(&[(0, 900)]), None);
    assert_eq!(meter.batch_byte_cap(10_000), 100);
}

#[test]
fn wall_clock_trips_once_the_deadline_has_passed() {
    let meter = BudgetMeter::new(Budgets {
        wall_clock: Some(Duration::from_millis(1)),
        ..budgets(None, None, None)
    });
    std::thread::sleep(Duration::from_millis(20));
    let err = meter.remaining_time().unwrap_err();
    assert_eq!(err.axis, BudgetAxis::WallClock);
    assert!(meter.reserve_calls(1).is_err());
}

#[test]
fn no_wall_clock_budget_never_trips() {
    let meter = BudgetMeter::new(budgets(None, None, None));
    assert_eq!(meter.remaining_time().unwrap(), None);
}

#[test]
fn page_commit_mirrors_byte_commit_semantics() {
    let meter = BudgetMeter::new(budgets(None, None, Some(3)));
    assert_eq!(meter.batch_page_cap(), 3);
    assert_eq!(meter.commit_pages_in_order(&[(0, 2), (1, 2)]), Some(1));
    assert_eq!(meter.pages_fetched(), 2);
}

#[test]
fn remaining_is_what_is_left_of_each_bounded_axis() {
    let meter = BudgetMeter::new(budgets(Some(5), Some(100), None));
    meter.reserve_calls(2).unwrap();
    assert_eq!(meter.commit_bytes_in_order(&[(0, 30)]), None);
    let left = meter.remaining();
    assert_eq!(left.max_calls, Some(3));
    assert_eq!(left.max_bytes, Some(70));
    assert_eq!(left.max_pages, None, "an unbounded axis stays unbounded");
    assert_eq!(left.wall_clock, None);
}

#[test]
fn charge_always_commits_and_names_the_axis_it_overran() {
    let meter = BudgetMeter::new(budgets(Some(3), Some(100), Some(2)));
    let within = Usage {
        calls: 2,
        bytes: 50,
        pages: 1,
    };
    assert_eq!(meter.charge(within), None);
    assert_eq!(meter.usage(), within);
    assert_eq!(
        meter.charge(Usage {
            calls: 0,
            bytes: 60,
            pages: 0,
        }),
        Some(BudgetAxis::Bytes)
    );
    assert_eq!(meter.bytes_in(), 110, "the overrun is still counted");
    assert_eq!(
        meter.charge(Usage {
            calls: 2,
            ..Usage::default()
        }),
        Some(BudgetAxis::Calls)
    );
}
