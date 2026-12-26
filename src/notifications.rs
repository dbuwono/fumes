use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{
    creds::Provider,
    pace::{Projection, projection},
    state::{Reading, WindowName},
};

/// A pace warning waits for a day of the week to pass, so the rate means something.
const PACE_SETTLE: i64 = 24 * 60 * 60;
/// It is only worth a warning when the week would end this long before the reset.
const PACE_MARGIN: i64 = 12 * 60 * 60;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    At80,
    At95,
    Reset,
    Pace,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Key {
    pub(crate) meter: u64,
    pub window: WindowName,
    pub resets_at: i64,
    pub kind: Kind,
}

impl Key {
    pub fn identifier(self) -> String {
        format!(
            "{}-{}-{}-{:?}",
            self.meter,
            self.window.label(),
            self.resets_at,
            self.kind
        )
    }
}

pub struct Notice {
    pub key: Key,
    pub provider: Provider,
    pub account_label: Option<String>,
    pub percent: f64,
    pub observed_at: i64,
}

pub fn decide(
    enabled: bool,
    meter: u64,
    window: WindowName,
    previous: Reading,
    new: Reading,
    observed_at: i64,
    sent: &BTreeSet<Key>,
) -> Vec<Key> {
    let mut notices = Vec::new();
    let Some(percent) = new.pct.filter(|pct| pct.is_finite() && *pct >= 0.0) else {
        return notices;
    };
    if !enabled || new.resets_at.is_some_and(|reset| reset <= observed_at) {
        return notices;
    }

    let mut add = |resets_at, kind| {
        let key = Key {
            meter,
            window,
            resets_at,
            kind,
        };
        if !sent.contains(&key) {
            notices.push(key);
        }
    };
    // A successful zero reading can confirm a reset even when the provider starts
    // its next timer only after the first use. A missing reading cannot confirm it.
    if new.resets_at.is_some() || percent == 0.0 {
        let previously_high = previous
            .resets_at
            .filter(|_| previous.pct.is_some_and(|pct| pct >= 80.0));
        let alerted_cycles = sent
            .iter()
            .filter(|key| key.meter == meter && key.window == window && key.kind == Kind::At80)
            .map(|key| key.resets_at);
        if let Some(ended) = alerted_cycles
            .chain(previously_high)
            .filter(|&reset| reset <= observed_at)
            .max()
        {
            add(ended, Kind::Reset);
        }
    }
    if let Some(reset) = new.resets_at {
        let previous_percent = previous
            .pct
            .filter(|_| previous.resets_at == Some(reset))
            .unwrap_or(0.0);
        for (threshold, kind) in [(80.0, Kind::At80), (95.0, Kind::At95)] {
            if previous_percent < threshold && percent >= threshold {
                add(reset, kind);
            }
        }
        if weekly_shortfall(window, new, observed_at).is_some() {
            add(reset, Kind::Pace);
        }
    }
    notices
}

/// Seconds until a weekly window runs out, when that is early enough to warn about.
/// Past 80% the threshold alerts take over.
pub fn weekly_shortfall(window: WindowName, reading: Reading, now: i64) -> Option<i64> {
    let (percent, reset) = (reading.pct?, reading.resets_at?);
    if window != WindowName::Week || percent >= 80.0 || reset - now > 7 * 24 * 60 * 60 - PACE_SETTLE
    {
        return None;
    }
    match projection(window, now, Some(reset), percent)? {
        Projection::RunsOutIn { seconds, .. } if reset - now - seconds > PACE_MARGIN => {
            Some(seconds)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(pct: f64, resets_at: i64) -> Reading {
        Reading {
            pct: Some(pct),
            resets_at: Some(resets_at),
        }
    }

    fn decide_session(
        enabled: bool,
        previous: Reading,
        new: Reading,
        observed_at: i64,
        sent: &BTreeSet<Key>,
    ) -> Vec<Key> {
        decide(
            enabled,
            4,
            WindowName::FiveHours,
            previous,
            new,
            observed_at,
            sent,
        )
    }

    #[test]
    fn detects_both_crossings_and_deduplicates_repeated_readings_and_recrossings() {
        let mut sent = BTreeSet::new();
        let before = reading(79.0, 100);
        let warning = reading(82.0, 100);
        let critical = reading(95.0, 100);
        let first = decide_session(true, before, warning, 10, &sent);
        assert_eq!(first[0].kind, Kind::At80);
        sent.extend(first);
        let second = decide_session(true, warning, critical, 20, &sent);
        assert_eq!(second[0].kind, Kind::At95);
        sent.extend(second);
        assert!(decide_session(true, critical, critical, 21, &sent).is_empty());
        assert!(decide_session(true, before, critical, 22, &sent).is_empty());
        let jump = decide_session(true, before, critical, 22, &BTreeSet::new());
        assert_eq!(
            jump.iter().map(|key| key.kind).collect::<Vec<_>>(),
            [Kind::At80, Kind::At95]
        );
    }

    #[test]
    fn detects_reset_once_and_starts_thresholds_again_for_the_new_cycle() {
        let before = reading(70.0, 100);
        let high = reading(96.0, 100);
        let next = reading(82.0, 200);
        let mut sent =
            BTreeSet::from_iter(decide_session(true, before, high, 90, &BTreeSet::new()));
        // A corrected reading below 80% does not erase the earlier crossing.
        let notices = decide_session(true, before, next, 105, &sent);
        assert_eq!(
            notices
                .iter()
                .map(|key| (key.kind, key.resets_at))
                .collect::<Vec<_>>(),
            [(Kind::Reset, 100), (Kind::At80, 200)]
        );
        sent.extend(notices);
        assert!(decide_session(true, before, next, 105, &sent).is_empty());
        assert!(decide_session(true, before, reading(5.0, 200), 105, &BTreeSet::new()).is_empty());
    }

    #[test]
    fn resets_when_a_provider_reports_fresh_zero_without_starting_its_next_timer() {
        let idle = Reading {
            pct: Some(0.0),
            resets_at: None,
        };
        let high = reading(82.0, 100);
        assert!(decide_session(true, high, idle, 99, &BTreeSet::new()).is_empty());
        let notices = decide_session(true, high, idle, 101, &BTreeSet::new());
        assert_eq!(notices[0].kind, Kind::Reset);
    }

    #[test]
    fn warns_once_a_week_when_the_weekly_pace_runs_out_early() {
        const DAY: i64 = 86_400;
        let reset = 7 * DAY;
        let weekly = |previous, new, now, sent: &BTreeSet<Key>| {
            decide(true, 4, WindowName::Week, previous, new, now, sent)
        };
        let half = reading(50.0, reset);
        // 50% after two days runs out on day four, three days before the reset.
        let notices = weekly(reading(40.0, reset), half, 2 * DAY, &BTreeSet::new());
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].kind, Kind::Pace);
        let sent = BTreeSet::from_iter(notices);
        assert!(weekly(half, reading(60.0, reset), 2 * DAY + 600, &sent).is_empty());

        let none = BTreeSet::new();
        // Too early in the week, on pace, too close to the reset, and a session window.
        assert!(weekly(half, reading(30.0, reset), DAY / 2, &none).is_empty());
        assert!(weekly(half, reading(28.0, reset), 2 * DAY, &none).is_empty());
        assert!(weekly(half, reading(75.0, reset), 5 * DAY, &none).is_empty());
        assert!(decide_session(true, half, reading(60.0, 18_000), 6_000, &none).is_empty());
    }

    #[test]
    fn ignores_disabled_missing_and_expired_readings() {
        let before = reading(79.0, 100);
        let high = reading(95.0, 100);
        let sent = BTreeSet::new();
        assert!(decide_session(false, before, high, 50, &sent).is_empty());
        assert!(decide_session(false, high, reading(3.0, 200), 105, &sent).is_empty());
        assert!(decide_session(true, high, Reading::default(), 105, &sent).is_empty());
        assert!(decide_session(true, before, high, 105, &sent).is_empty());
    }
}
