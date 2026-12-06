mod common;

use common::at;
use inventory_ui::cron::{next_run, parse, previous_run};
use inventory_ui::time::iso;

fn prev(expr: &str) -> String {
    iso(previous_run(&parse(expr).unwrap(), at("2026-12-05T22:30:00Z")).unwrap())
}
fn next(expr: &str) -> String {
    iso(next_run(&parse(expr).unwrap(), at("2026-12-05T22:30:00Z")).unwrap())
}

#[test]
fn finds_the_runs_of_a_daily_schedule_in_utc() {
    assert_eq!(prev("30 3 * * *"), "2026-12-05T03:30:00.000Z");
    assert_eq!(next("30 3 * * *"), "2026-12-06T03:30:00.000Z");
}

#[test]
fn handles_steps_ranges_and_lists() {
    assert_eq!(prev("15 */6 * * *"), "2026-12-05T18:15:00.000Z");
    assert_eq!(next("15 */6 * * *"), "2026-12-06T00:15:00.000Z");
    // 2026-12-05 is a Saturday
    assert_eq!(next("0 9 * * 1-5"), "2026-12-07T09:00:00.000Z");
    assert_eq!(prev("0,30 8,20 * * *"), "2026-12-05T20:30:00.000Z");
    assert_eq!(next("10-40/15 * * * *"), "2026-12-05T22:40:00.000Z");
}

#[test]
fn applies_the_either_day_rule_when_both_day_fields_are_set() {
    // the 1st of the month or any Monday
    assert_eq!(next("0 0 1 * 1"), "2026-12-07T00:00:00.000Z");
}

#[test]
fn understands_the_macros_and_sunday_as_7() {
    assert_eq!(next("@daily"), "2026-12-06T00:00:00.000Z");
    assert_eq!(next("0 12 * * 7"), "2026-12-06T12:00:00.000Z");
}

#[test]
fn a_run_exactly_at_the_given_time_is_the_previous_run_not_the_next() {
    assert_eq!(prev("30 22 * * *"), "2026-12-05T22:30:00.000Z");
    assert_eq!(next("30 22 * * *"), "2026-12-06T22:30:00.000Z");
}

#[test]
fn refuses_what_it_cannot_evaluate() {
    for bad in ["", "* * * *", "61 * * * *", "0 0 * * MON", "H 3 * * *", "0 0 0 3 * * *", "*/0 * * * *", "5-1 * * * *", "99999999999 * * * *"] {
        assert_eq!(parse(bad), None, "{bad}");
    }
}
