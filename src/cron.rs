//! Five-field cron schedules (minute hour day-of-month month day-of-week), as Kubernetes CronJobs
//! use them, evaluated in UTC: a CronJob without `timeZone` runs on the controller's zone, UTC on
//! this kind of cluster. Supports `*`, numbers, ranges, lists, steps and the @ macros. Anything
//! else makes `parse` return `None`, and the page then shows no next or missed run.

use chrono::{Datelike, Duration, DurationRound, Timelike};
use regex::Regex;
use std::sync::LazyLock;

use crate::time::Time;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    minutes: u64,
    hours: u64,
    days: u64,
    months: u64,
    weekdays: u64,
    /// Both day fields restricted: a day matches when either matches (standard cron rule)
    day_or: bool,
}

static PART: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\*|\d+(?:-\d+)?)(?:/(\d+))?$").unwrap());

fn macro_of(expression: &str) -> Option<&'static str> {
    Some(match expression {
        "@yearly" | "@annually" => "0 0 1 1 *",
        "@monthly" => "0 0 1 * *",
        "@weekly" => "0 0 * * 0",
        "@daily" | "@midnight" => "0 0 * * *",
        "@hourly" => "0 * * * *",
        _ => return None,
    })
}

/// The values a field allows, as bits
fn field(text: &str, min: u32, max: u32) -> Option<u64> {
    let mut bits = 0u64;
    for part in text.split(',') {
        let m = PART.captures(part)?;
        let range = m.get(1)?.as_str();
        let step = match m.get(2) {
            None => 1,
            Some(s) => s.as_str().parse::<u32>().ok()?,
        };
        if step < 1 {
            return None;
        }
        let (lo, hi) = if range == "*" {
            (min, max)
        } else {
            let mut ends = range.split('-').map(|n| n.parse::<u32>().ok());
            let a = ends.next()??;
            let b = match ends.next() {
                Some(b) => b?,
                None if m.get(2).is_none() => a,
                None => max,
            };
            (a, b)
        };
        if lo < min || hi > max || lo > hi {
            return None;
        }
        let mut v = lo;
        while v <= hi {
            bits |= 1 << v;
            v += step;
        }
    }
    Some(bits)
}

pub fn parse(expression: &str) -> Option<Cron> {
    let trimmed = expression.trim();
    let text = macro_of(trimmed).unwrap_or(trimmed);
    let fields: Vec<&str> = text.split_whitespace().collect();
    let [mi, ho, dm, mo, dw] = fields.as_slice() else { return None };
    let weekdays_raw = field(dw, 0, 7)?;
    // 7 is Sunday too
    let weekdays = (weekdays_raw & 0x7f) | ((weekdays_raw >> 7) & 1);
    Some(Cron {
        minutes: field(mi, 0, 59)?,
        hours: field(ho, 0, 23)?,
        days: field(dm, 1, 31)?,
        months: field(mo, 1, 12)?,
        weekdays,
        day_or: !dm.starts_with('*') && !dw.starts_with('*'),
    })
}

fn has(bits: u64, v: u32) -> bool {
    bits & (1 << v) != 0
}

fn matches(c: &Cron, t: Time) -> bool {
    if !has(c.minutes, t.minute()) || !has(c.hours, t.hour()) || !has(c.months, t.month()) {
        return false;
    }
    let dom = has(c.days, t.day());
    let dow = has(c.weekdays, t.weekday().num_days_from_sunday());
    if c.day_or { dom || dow } else { dom && dow }
}

/// Far enough for any daily, weekly or monthly schedule
const SEARCH_LIMIT_MINUTES: i64 = 60 * 24 * 32;

fn floor_minute(t: Time) -> Time {
    t.duration_trunc(Duration::minutes(1)).unwrap_or(t)
}

/// The latest scheduled time at or before `at`, within 32 days
pub fn previous_run(c: &Cron, at: Time) -> Option<Time> {
    let start = floor_minute(at);
    (0..SEARCH_LIMIT_MINUTES).map(|i| start - Duration::minutes(i)).find(|t| matches(c, *t))
}

/// The first scheduled time strictly after `at`, within 32 days
pub fn next_run(c: &Cron, at: Time) -> Option<Time> {
    let start = floor_minute(at);
    (1..=SEARCH_LIMIT_MINUTES).map(|i| start + Duration::minutes(i)).find(|t| matches(c, *t))
}
