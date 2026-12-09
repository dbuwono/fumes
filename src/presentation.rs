use fumes::{
    creds::Provider,
    state::{Meter, WindowName},
};
use time::{Date, OffsetDateTime};

pub const CRITICAL_PCT: f64 = 90.0;

#[derive(Debug, PartialEq, Eq)]
pub enum BarColor {
    Green,
    Orange,
    Red,
}

pub fn bar_color(percent: f64, delta: Option<f64>) -> BarColor {
    if percent >= CRITICAL_PCT {
        BarColor::Red
    } else if delta.is_some_and(|delta| delta > 10.0) {
        BarColor::Orange
    } else {
        BarColor::Green
    }
}

pub fn expected_percent(window: WindowName, now: i64, reset: Option<i64>) -> Option<f64> {
    let reset = reset?;
    let seconds = window_seconds(window, reset)?;
    let remaining = reset.saturating_sub(now).clamp(0, seconds);
    Some(100.0 * (seconds - remaining) as f64 / seconds as f64)
}

fn window_seconds(window: WindowName, reset: i64) -> Option<i64> {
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

pub fn pace_delta(percent: f64, expected: Option<f64>) -> Option<f64> {
    expected.map(|expected| percent - expected)
}

pub fn pace_text(delta: Option<f64>) -> String {
    match delta {
        None => "Not started".into(),
        Some(delta) if delta > 5.0 => format!("Ahead of pace +{delta:.0}%"),
        Some(delta) if delta < -5.0 => format!("Under pace −{:.0}%", -delta),
        Some(_) => "On pace".into(),
    }
}

pub fn countdown(now: i64, reset: i64) -> String {
    let seconds = reset.saturating_sub(now).max(0);
    let minutes = (seconds / 60).max(i64::from(seconds > 0));
    let hours = minutes / 60;
    let days = hours / 24;
    match (days, hours % 24, minutes % 60) {
        (0, 0, minutes) => format!("{minutes}m"),
        (0, hours, minutes) => format!("{hours}h {minutes}m"),
        (days, 0, _) => format!("{days}d"),
        (days, hours, _) => format!("{days}d {hours}h"),
    }
}

pub fn update_text(age: Option<i64>) -> String {
    match age {
        None => "Waiting for usage".into(),
        Some(0..=59) => "Updated just now".into(),
        Some(age) if age < 3600 => format!("Updated {} min ago", age / 60),
        Some(age) if age < 86_400 => format!("Updated {}h ago", age / 3600),
        Some(age) => format!("Updated {}d ago", age / 86_400),
    }
}

#[derive(Debug, PartialEq)]
pub struct ProviderNumbers {
    pub provider: Provider,
    pub session: Option<f64>,
    pub weekly: Option<f64>,
}

pub fn status_numbers(meters: &[Meter], providers: &[Provider]) -> Vec<ProviderNumbers> {
    let mut groups = Vec::new();
    for &provider in providers {
        if groups
            .iter()
            .any(|group: &ProviderNumbers| group.provider == provider)
        {
            continue;
        }
        let accounts = meters
            .iter()
            .filter(|meter| meter.source.provider() == provider);
        let highest = |window| {
            accounts
                .clone()
                .filter_map(|meter| meter.reading(window).pct)
                .reduce(f64::max)
        };
        let session = highest(WindowName::FiveHours);
        let weekly = highest(WindowName::Week);
        if session.is_some() || weekly.is_some() || highest(WindowName::Month).is_some() {
            groups.push(ProviderNumbers {
                provider,
                session,
                weekly,
            });
        }
    }
    groups
}

pub fn tab_order(meters: &[Meter]) -> Vec<usize> {
    Provider::ALL
        .iter()
        .flat_map(|&provider| {
            meters
                .iter()
                .enumerate()
                .filter(move |(_, meter)| meter.source.provider() == provider)
                .map(|(index, _)| index)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use fumes::{
        config::Config,
        creds::Source,
        fetch::Usage,
        state::{State, Window},
    };
    use time::macros::datetime;

    use super::*;

    #[test]
    fn expected_pace_uses_elapsed_window_time_and_calendar_months() {
        let reset = datetime!(2024-03-01 00:00 UTC).unix_timestamp();
        assert_eq!(
            expected_percent(WindowName::FiveHours, reset - 9000, Some(reset)),
            Some(50.0)
        );
        assert_eq!(
            expected_percent(WindowName::Week, reset + 60, Some(reset)),
            Some(100.0)
        );
        assert_eq!(
            expected_percent(WindowName::Week, reset - 800_000, Some(reset)),
            Some(0.0)
        );
        assert_eq!(
            expected_percent(WindowName::Month, reset - 29 * 43_200, Some(reset)),
            Some(50.0)
        );
        let reset = datetime!(2025-03-31 00:00 UTC).unix_timestamp();
        assert_eq!(
            expected_percent(WindowName::Month, reset - 31 * 43_200, Some(reset)),
            Some(50.0)
        );
        assert_eq!(expected_percent(WindowName::Month, reset, None), None);
    }

    #[test]
    fn describes_pace_with_inclusive_five_point_tolerance() {
        assert_eq!(pace_text(pace_delta(0.0, None)), "Not started");
        assert_eq!(pace_text(pace_delta(55.0, Some(50.0))), "On pace");
        assert_eq!(pace_text(pace_delta(45.0, Some(50.0))), "On pace");
        assert_eq!(
            pace_text(pace_delta(64.0, Some(52.0))),
            "Ahead of pace +12%"
        );
        assert_eq!(pace_text(pace_delta(61.0, Some(70.0))), "Under pace −9%");
    }

    #[test]
    fn formats_reset_countdowns() {
        assert_eq!(countdown(0, 38 * 60), "38m");
        assert_eq!(countdown(0, 92 * 60), "1h 32m");
        assert_eq!(countdown(0, 64 * 3600), "2d 16h");
        assert_eq!(countdown(0, 480 * 3600), "20d");
        assert_eq!(countdown(100, 20), "0m");
    }

    #[test]
    fn projects_only_after_the_first_tenth_of_the_window() {
        let project =
            |elapsed, percent| projection(WindowName::FiveHours, elapsed, Some(18_000), percent);
        assert_eq!(project(1799, 40.0), None);
        assert_eq!(
            project(1800, 50.0),
            Some(Projection::RunsOutIn {
                seconds: 1800,
                urgent: false,
            })
        );
        assert_eq!(
            project(8400, 80.0),
            Some(Projection::RunsOutIn {
                seconds: 2100,
                urgent: false,
            })
        );
        assert_eq!(
            project(9000, 95.0),
            Some(Projection::RunsOutIn {
                seconds: 474,
                urgent: true,
            })
        );
        assert_eq!(project(9000, 40.0), None);
        assert_eq!(project(9000, 50.0), None);
        assert_eq!(project(9000, 0.0), None);
        assert_eq!(project(60, 100.0), Some(Projection::LimitReached));
    }

    #[test]
    fn usage_color_prioritizes_critical_percent_over_pace() {
        assert_eq!(bar_color(80.0, None), BarColor::Green);
        assert_eq!(bar_color(80.0, Some(10.0)), BarColor::Green);
        assert_eq!(bar_color(80.0, Some(10.1)), BarColor::Orange);
        assert_eq!(bar_color(90.0, Some(-10.0)), BarColor::Red);
    }

    #[test]
    fn status_takes_independent_provider_maxima_in_config_order() {
        let home = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("test-status-{}", std::process::id()));
        let config_path = home.join(".config/fumes/config.toml");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        std::fs::write(
            &config_path,
            r#"
            [[claude]]
            label = "Primary"
            config_dir = "~/.claude"
            [[claude]]
            label = "Work"
            config_dir = "~/.claude-work"
        "#,
        )
        .unwrap();
        let config = Config::from_home(&home, false, None).unwrap();
        let mut state = State::load(&config);
        assert!(status_numbers(&state.meters, &config.menubar).is_empty());
        let result = |source, session, weekly| {
            (
                source,
                Ok(Usage {
                    windows: vec![
                        Window {
                            name: WindowName::FiveHours,
                            pct: session,
                            resets_at: None,
                        },
                        Window {
                            name: WindowName::Week,
                            pct: weekly,
                            resets_at: None,
                        },
                    ],
                    note: None,
                    observed_at: 0,
                }),
            )
        };
        state
            .apply([
                result(Source::Claude(0), Some(64.0), Some(5.0)),
                result(Source::Claude(1), Some(4.0), Some(61.0)),
                result(Source::Codex, Some(93.0), None),
            ])
            .unwrap();
        let providers = [
            Provider::Codex,
            Provider::OpenCode,
            Provider::Claude,
            Provider::Codex,
        ];
        assert_eq!(
            status_numbers(&state.meters, &providers),
            [
                ProviderNumbers {
                    provider: Provider::Codex,
                    session: Some(93.0),
                    weekly: None
                },
                ProviderNumbers {
                    provider: Provider::Claude,
                    session: Some(64.0),
                    weekly: Some(61.0)
                },
            ]
        );

        state.meters.rotate_left(2);
        let order = tab_order(&state.meters);
        assert_eq!(order, [2, 3, 0, 1]);
        assert_eq!(
            order
                .iter()
                .map(|&index| state.meters[index].tab_label())
                .collect::<Vec<_>>(),
            ["Primary", "Work", "Codex", "OpenCode"]
        );
        std::fs::remove_dir_all(home).unwrap();
    }
}
