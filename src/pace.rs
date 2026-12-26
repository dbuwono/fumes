use time::{Date, OffsetDateTime};

use crate::state::WindowName;

pub fn window_seconds(window: WindowName, reset: i64) -> Option<i64> {
    Some(match window {
        WindowName::FiveHours => 5 * 60 * 60,
        WindowName::Week => 7 * 24 * 60 * 60,
        WindowName::Month => {
            let end = OffsetDateTime::from_unix_timestamp(reset).ok()?.date();
            let year = end.year() - i32::from(end.month() == time::Month::January);
            let month = end.month().previous();
            let start =
                Date::from_calendar_date(year, month, end.day().min(month.length(year))).ok()?;
            (end - start).whole_seconds()
        }
    })
}

#[derive(Debug, PartialEq)]
pub enum Projection {
    RunsOutIn { seconds: i64, urgent: bool },
    LimitReached,
}

pub fn projection(
    window: WindowName,
    now: i64,
    reset: Option<i64>,
    percent: f64,
) -> Option<Projection> {
    let reset = reset?;
    if percent >= 100.0 {
        return Some(Projection::LimitReached);
    }
    let remaining = reset.saturating_sub(now);
    let length = window_seconds(window, reset)?;
    let elapsed = length.saturating_sub(remaining);
    if percent <= 0.0 || remaining <= 0 || elapsed < length / 10 {
        return None;
    }

    let rate = percent / elapsed as f64;
    let time_to_full = (100.0 - percent) / rate;
    (time_to_full < remaining as f64).then_some(Projection::RunsOutIn {
        seconds: time_to_full.ceil() as i64,
        urgent: time_to_full < 30.0 * 60.0,
    })
}
