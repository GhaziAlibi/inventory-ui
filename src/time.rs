//! Times as the pages and logs show them

use std::sync::Arc;

use chrono::{DateTime, SecondsFormat, Utc};

pub type Time = DateTime<Utc>;

/// The current time; tests replace it with a fixed one
pub type Clock = Arc<dyn Fn() -> Time + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(Utc::now)
}

/// "2026-12-05T22:30:00.000Z"
pub fn iso(t: Time) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// "2026-12-05 22:30 UTC"
pub fn utc(t: Time) -> String {
    t.format("%Y-%m-%d %H:%M UTC").to_string()
}

/// Kubernetes timestamps (RFC 3339); anything else is no time
pub fn parse(text: &str) -> Option<Time> {
    DateTime::parse_from_rfc3339(text).ok().map(|t| t.with_timezone(&Utc))
}

/// "5 min ago", "in 3 h", "just now"
pub fn relative(t: Time, now: Time) -> String {
    let diff = (t - now).num_milliseconds();
    let abs = diff.unsigned_abs() as f64;
    let future = diff > 0;
    if abs < 45_000.0 {
        return if future { "in a moment".into() } else { "just now".into() };
    }
    let text = if abs < 3_600_000.0 {
        format!("{} min", (abs / 60_000.0).round())
    } else if abs < 48.0 * 3_600_000.0 {
        format!("{} h", (abs / 3_600_000.0).round())
    } else {
        format!("{} d", (abs / 86_400_000.0).round())
    };
    if future { format!("in {text}") } else { format!("{text} ago") }
}
