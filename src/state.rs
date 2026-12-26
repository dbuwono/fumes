use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::PathBuf,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::{
    config::Config,
    creds::{CredentialError, Source},
    fetch::{POLL_INTERVAL, PollError, PollResult, Usage},
    notifications::{self, Key, Kind, Notice},
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowName {
    FiveHours,
    Week,
    Month,
}

impl WindowName {
    pub fn label(self) -> &'static str {
        match self {
            Self::FiveHours => "Session",
            Self::Week => "Weekly",
            Self::Month => "Monthly",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::FiveHours => 0,
            Self::Week => 1,
            Self::Month => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reset {
    Timestamp(i64),
    AfterSeconds(i64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub name: WindowName,
    pub pct: Option<f64>,
    pub resets_at: Option<Reset>,
}

impl Window {
    pub fn empty(name: WindowName) -> Self {
        Self {
            name,
            pct: None,
            resets_at: None,
        }
    }

    pub(crate) fn from_fields(name: WindowName, pct: &Value, resets_at: Option<Reset>) -> Self {
        Self {
            name,
            pct: pct.as_f64().filter(|value| *value >= 0.0),
            resets_at,
        }
    }
}

#[derive(Debug)]
pub struct ParseError;

pub(crate) fn parse_object(body: &str) -> Result<Value, ParseError> {
    let value: Value = serde_json::from_str(body).map_err(|_| ParseError)?;
    value.is_object().then_some(value).ok_or(ParseError)
}

pub(crate) fn iso_reset(value: &Value) -> Option<Reset> {
    let timestamp = OffsetDateTime::parse(value.as_str()?, &Rfc3339).ok()?;
    Some(Reset::Timestamp(timestamp.unix_timestamp()))
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
pub struct Reading {
    pub pct: Option<f64>,
    pub resets_at: Option<i64>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct Snapshot {
    observed_at: i64,
    windows: [Reading; 3],
}

impl Snapshot {
    fn from_usage(usage: Usage, previous: Option<&Self>) -> Self {
        let mut windows = [Reading::default(); 3];
        for window in usage.windows {
            let index = window.name.index();
            let resets_at = match window.resets_at {
                Some(Reset::Timestamp(timestamp)) => Some(timestamp),
                Some(Reset::AfterSeconds(delay)) => {
                    usage.observed_at.checked_add(delay).map(|reset| {
                        // A relative timer can shift by a few seconds between requests.
                        // Keep its cycle ID stable across that network and rounding drift.
                        previous
                            .and_then(|snapshot| snapshot.windows[index].resets_at)
                            .filter(|last| last.abs_diff(reset) <= 10)
                            .unwrap_or(reset)
                    })
                }
                None => None,
            };
            windows[index] = Reading {
                pct: window.pct,
                resets_at,
            };
        }
        Self {
            observed_at: usage.observed_at,
            windows,
        }
    }
}

pub struct Meter {
    pub source: Source,
    pub account_label: Option<String>,
    pub note: Option<&'static str>,
    pub error: Option<PollError>,
    id: u64,
    last_good: Option<Snapshot>,
    /// Share of the weekly limit used on each local day, by day number.
    history: BTreeMap<i64, f64>,
}

impl Meter {
    fn new(source: Source, id: u64, account_label: Option<String>) -> Self {
        Self {
            source,
            id,
            account_label,
            last_good: None,
            history: BTreeMap::new(),
            note: None,
            error: None,
        }
    }

    pub fn tab_label(&self) -> &str {
        self.account_label
            .as_deref()
            .unwrap_or_else(|| self.source.provider().name())
    }

    pub fn window_names(&self) -> &[WindowName] {
        use WindowName::{FiveHours, Month, Week};
        match self.source {
            Source::OpenCode => &[FiveHours, Week, Month],
            _ => &[FiveHours, Week],
        }
    }

    pub fn reading(&self, name: WindowName) -> Reading {
        self.last_good
            .as_ref()
            .map_or_else(Reading::default, |snapshot| snapshot.windows[name.index()])
    }

    /// Weekly use on each of the seven days ending today, oldest first.
    pub fn week_history(&self, today: i64) -> [f64; 7] {
        std::array::from_fn(|index| {
            self.history
                .get(&(today - 6 + index as i64))
                .copied()
                .unwrap_or(0.0)
        })
    }

    pub fn age(&self, now: i64) -> Option<i64> {
        self.last_good
            .as_ref()
            .map(|snapshot| now.saturating_sub(snapshot.observed_at).max(0))
    }

    pub fn failure_reason(&self) -> Option<String> {
        let reason = match self.error? {
            PollError::Credentials(CredentialError::Missing) => "no credentials",
            PollError::Credentials(CredentialError::Expired) => match self.source {
                Source::Claude(_) => "token expired, run claude",
                Source::Codex => "token expired, run codex",
                Source::OpenCode => "key rejected, run opencode",
            },
            PollError::RateLimited { .. } => "rate limited",
            PollError::Http(404) => "endpoint changed (HTTP 404)",
            PollError::Http(status) => return Some(format!("request failed (HTTP {status})")),
            PollError::Network => "network error",
            PollError::Schema => "usage response changed",
        };
        Some(reason.into())
    }

    fn notifications(&self, snapshot: &Snapshot, sent: &mut BTreeSet<Key>) -> Vec<Notice> {
        let mut notices = Vec::new();
        for &window in self.window_names() {
            let new = snapshot.windows[window.index()];
            let Some(percent) = new.pct else {
                continue;
            };
            let previous = self.reading(window);
            let previous = match (&self.last_good, previous.resets_at) {
                (Some(last), Some(reset)) if reset <= last.observed_at => Reading::default(),
                _ => previous,
            };
            for key in notifications::decide(
                true,
                self.id,
                window,
                previous,
                new,
                snapshot.observed_at,
                sent,
            ) {
                if key.kind == Kind::Pace {
                    // A week that never reached 80% leaves no reset to clear its warning.
                    sent.retain(|entry| {
                        entry.meter != self.id || entry.window != window || entry.kind != Kind::Pace
                    });
                }
                if key.kind == Kind::Reset {
                    sent.retain(|entry| {
                        entry.meter != self.id
                            || entry.window != window
                            || entry.resets_at >= key.resets_at
                    });
                }
                sent.insert(key);
                notices.push(Notice {
                    key,
                    provider: self.source.provider(),
                    account_label: self.account_label.clone(),
                    percent,
                    observed_at: snapshot.observed_at,
                });
            }
        }
        notices
    }
}

#[derive(Default, Deserialize, Serialize)]
struct SavedState<S> {
    selected_tab: Option<u64>,
    snapshots: BTreeMap<u64, S>,
    #[serde(default)]
    notification_authorization_requested: bool,
    #[serde(default)]
    sent_notifications: BTreeSet<Key>,
    #[serde(default)]
    history: BTreeMap<u64, BTreeMap<i64, f64>>,
}

/// How much of the weekly limit was used between two readings.
fn weekly_burn(previous: Option<&Snapshot>, new: &Snapshot) -> f64 {
    let index = WindowName::Week.index();
    let (Some(previous), Some(percent)) = (previous, new.windows[index].pct) else {
        return 0.0;
    };
    let before = previous.windows[index];
    let Some(prior) = before.pct else {
        return 0.0;
    };
    // After a long gap there is no telling which day the use belongs to.
    if new.observed_at - previous.observed_at > DAY {
        return 0.0;
    }
    let same_cycle = match (before.resets_at, new.windows[index].resets_at) {
        (Some(old), Some(new)) => old.abs_diff(new) < 3_600,
        (old, new) => old == new,
    };
    if same_cycle {
        (percent - prior).max(0.0)
    } else {
        percent
    }
}

const DAY: i64 = 86_400;

pub struct State {
    pub meters: Vec<Meter>,
    /// Seconds east of UTC, so a day in the history is a local day.
    pub utc_offset: i64,
    path: PathBuf,
    selected_tab: Option<u64>,
    notifications_enabled: bool,
    notification_authorization_requested: bool,
    sent_notifications: BTreeSet<Key>,
}

impl State {
    pub fn load(config: &Config) -> Self {
        let path = config.state_path().to_owned();
        let saved = fs::read(&path)
            .ok()
            .and_then(|data| {
                serde_json::from_slice::<SavedState<Snapshot>>(&data)
                    .or_else(|_| {
                        serde_json::from_slice(&data).map(|snapshots| SavedState {
                            snapshots,
                            ..SavedState::default()
                        })
                    })
                    .ok()
            })
            .unwrap_or_default();

        let mut meters: Vec<_> = config
            .claude_accounts
            .iter()
            .enumerate()
            .map(|(index, account)| {
                let dir: PathBuf = config.claude_dir(account).components().collect();
                let digest = Sha256::digest(dir.as_os_str().as_encoded_bytes());
                let id = u64::from_be_bytes(digest[..8].try_into().expect("8-byte digest prefix"))
                    | (1 << 63);
                Meter::new(Source::Claude(index), id, Some(account.label.clone()))
            })
            .collect();
        meters.extend([
            Meter::new(Source::Codex, 0, None),
            Meter::new(Source::OpenCode, 1, None),
        ]);
        for meter in &mut meters {
            meter.last_good = saved.snapshots.get(&meter.id).cloned();
            meter.history = saved.history.get(&meter.id).cloned().unwrap_or_default();
        }
        Self {
            meters,
            utc_offset: 0,
            path,
            selected_tab: saved.selected_tab,
            notifications_enabled: config.notifications,
            notification_authorization_requested: saved.notification_authorization_requested,
            sent_notifications: saved.sent_notifications,
        }
    }

    pub fn day(&self, now: i64) -> i64 {
        (now + self.utc_offset).div_euclid(DAY)
    }

    pub fn selected_meter(&self) -> usize {
        self.meters
            .iter()
            .position(|meter| Some(meter.id) == self.selected_tab)
            .unwrap_or(0)
    }

    pub fn select_meter(&mut self, index: usize) -> io::Result<()> {
        if let Some(meter) = self.meters.get(index) {
            self.selected_tab = Some(meter.id);
            self.save(&self.sent_notifications)?;
        }
        Ok(())
    }

    pub fn begin_notification_authorization(&mut self) -> io::Result<bool> {
        if !self.notifications_enabled || self.notification_authorization_requested {
            return Ok(false);
        }
        self.notification_authorization_requested = true;
        if let Err(error) = self.save(&self.sent_notifications) {
            self.notification_authorization_requested = false;
            return Err(error);
        }
        Ok(true)
    }

    pub fn apply(
        &mut self,
        results: impl IntoIterator<Item = PollResult>,
    ) -> io::Result<Vec<Notice>> {
        let mut updated = false;
        let mut sent = self.sent_notifications.clone();
        let mut notices = Vec::new();
        for (source, result) in results {
            let Some(meter) = self.meters.iter_mut().find(|meter| meter.source == source) else {
                continue;
            };
            match result {
                Ok(usage) => {
                    if meter
                        .last_good
                        .as_ref()
                        .is_some_and(|last| last.observed_at > usage.observed_at)
                    {
                        continue;
                    }
                    meter.note = usage.note;
                    let snapshot = Snapshot::from_usage(usage, meter.last_good.as_ref());
                    let age = OffsetDateTime::now_utc()
                        .unix_timestamp()
                        .saturating_sub(snapshot.observed_at);
                    if self.notifications_enabled && age < POLL_INTERVAL.as_secs() as i64 {
                        notices.extend(meter.notifications(&snapshot, &mut sent));
                    }
                    let burned = weekly_burn(meter.last_good.as_ref(), &snapshot);
                    if burned > 0.0 {
                        let day = (snapshot.observed_at + self.utc_offset).div_euclid(DAY);
                        *meter.history.entry(day).or_default() += burned;
                        meter.history.retain(|&past, _| past > day - 7);
                    }
                    meter.last_good = Some(snapshot);
                    meter.error = None;
                    updated = true;
                }
                Err(error) => meter.error = Some(error),
            }
        }
        if updated {
            self.save(&sent)?;
            self.sent_notifications = sent;
        }
        Ok(notices)
    }

    fn save(&self, sent: &BTreeSet<Key>) -> io::Result<()> {
        let snapshots: BTreeMap<_, _> = self
            .meters
            .iter()
            .filter_map(|meter| Some((meter.id, meter.last_good.as_ref()?)))
            .collect();
        let data = serde_json::to_vec(&SavedState {
            selected_tab: self.selected_tab,
            snapshots,
            notification_authorization_requested: self.notification_authorization_requested,
            sent_notifications: sent.clone(),
            history: self
                .meters
                .iter()
                .filter(|meter| !meter.history.is_empty())
                .map(|meter| (meter.id, meter.history.clone()))
                .collect(),
        })?;
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let temporary = self
            .path
            .with_extension(format!("json.{}.tmp", std::process::id()));
        let result = fs::write(&temporary, data).and_then(|()| fs::rename(&temporary, &self.path));
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_legacy_state_and_preserves_it_when_selecting_a_tab() {
        let home = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("test-legacy-state-{}", std::process::id()));
        let config = Config::from_home(&home, false, None).unwrap();
        let path = config.state_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            r#"{"0":{"observed_at":1800000000,"windows":[{"pct":93},{},{}]}}"#,
        )
        .unwrap();

        let mut state = State::load(&config);
        assert_eq!(state.selected_meter(), 0);
        assert_eq!(
            state.meters[1].reading(WindowName::FiveHours).pct,
            Some(93.0)
        );
        state.select_meter(1).unwrap();
        let restored = State::load(&config);
        assert_eq!(restored.selected_meter(), 1);
        assert_eq!(
            restored.meters[1].reading(WindowName::FiveHours).pct,
            Some(93.0)
        );
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn persists_readings_and_keeps_last_good_on_failure() {
        let home = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("test-state-{}", std::process::id()));
        let config = Config::from_home(&home, false, None).unwrap();
        let mut state = State::load(&config);
        let now = 1_800_000_000;

        state
            .apply(vec![(
                Source::Codex,
                Ok(Usage {
                    windows: vec![
                        Window {
                            name: WindowName::FiveHours,
                            pct: Some(20.0),
                            resets_at: Some(Reset::Timestamp(now + 4_000)),
                        },
                        Window {
                            name: WindowName::Week,
                            pct: Some(62.0),
                            resets_at: Some(Reset::AfterSeconds(10_000)),
                        },
                    ],
                    note: Some("Plus"),
                    observed_at: now,
                }),
            )])
            .unwrap();

        let path = config.state_path();
        let saved = fs::read_to_string(path).unwrap();
        assert!(!saved.contains("Plus"));
        assert!(!saved.contains("Codex"));
        assert!(!saved.contains("Week"));

        state
            .apply([(
                Source::Codex,
                Err(PollError::RateLimited { retry_at: None }),
            )])
            .unwrap();
        let meter = &state.meters[1];
        assert_eq!(meter.failure_reason().as_deref(), Some("rate limited"));
        assert_eq!(meter.age(now + 2_820), Some(2_820));
        assert_eq!(meter.reading(WindowName::Week).pct, Some(62.0));
        assert_eq!(fs::read_to_string(path).unwrap(), saved);

        state.select_meter(1).unwrap();
        let restored = State::load(&config);
        assert_eq!(restored.selected_meter(), 1);
        let meter = &restored.meters[1];
        assert_eq!(meter.reading(WindowName::FiveHours).pct, Some(20.0));
        assert_eq!(
            meter.reading(WindowName::Week).resets_at,
            Some(now + 10_000)
        );
        assert!(meter.note.is_none());
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn records_weekly_use_by_day_across_a_reset() {
        let home = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("test-history-{}", std::process::id()));
        let config = Config::from_home(&home, false, None).unwrap();
        let mut state = State::load(&config);
        let start = 20_000 * DAY;
        let read = |state: &mut State, at, pct, reset| {
            state
                .apply([(
                    Source::Codex,
                    Ok(Usage {
                        windows: vec![Window {
                            name: WindowName::Week,
                            pct: Some(pct),
                            resets_at: Some(Reset::Timestamp(reset)),
                        }],
                        note: None,
                        observed_at: at,
                    }),
                )])
                .unwrap();
        };
        let reset = start + 2 * DAY;
        // The first reading has nothing to compare with, so its 40% belongs to no day.
        read(&mut state, start, 40.0, reset);
        read(&mut state, start + 3_600, 46.0, reset + 5);
        read(&mut state, start + DAY + 60, 55.0, reset);
        // A new cycle starts from zero; a gap of more than a day is not guessed at.
        read(&mut state, start + 2 * DAY + 60, 3.0, reset + 7 * DAY);
        read(&mut state, start + 4 * DAY, 30.0, reset + 7 * DAY);

        let state = State::load(&config);
        let today = state.day(start + 4 * DAY);
        assert_eq!(
            state.meters[1].week_history(today),
            [0.0, 0.0, 6.0, 9.0, 3.0, 0.0, 0.0]
        );
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn persists_notification_deduplication_and_first_launch_authorization() {
        let home = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("test-notifications-{}", std::process::id()));
        let config = Config::from_home(&home, false, None).unwrap();
        let mut state = State::load(&config);
        assert!(state.begin_notification_authorization().unwrap());
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let usage = |pct, observed_at, reset| {
            (
                Source::Codex,
                Ok(Usage {
                    windows: vec![Window {
                        name: WindowName::FiveHours,
                        pct: Some(pct),
                        resets_at: Some(reset),
                    }],
                    note: None,
                    observed_at,
                }),
            )
        };
        let reset = Reset::Timestamp(now + 1800);
        let notices = state.apply([usage(82.0, now - 30, reset)]).unwrap();
        assert_eq!(notices[0].key.kind, Kind::At80);

        let mut state = State::load(&config);
        assert!(!state.begin_notification_authorization().unwrap());
        assert!(
            state
                .apply([(Source::Codex, Err(PollError::Network))])
                .unwrap()
                .is_empty()
        );
        assert!(
            state
                .apply([usage(97.0, now - 45, reset)])
                .unwrap()
                .is_empty()
        );
        assert!(
            state
                .apply([usage(77.0, now - 10, reset)])
                .unwrap()
                .is_empty()
        );
        // A relative reset drifts a second, but a recrossing still belongs to the same cycle.
        assert!(
            state
                .apply([usage(82.0, now - 5, Reset::AfterSeconds(1806))])
                .unwrap()
                .is_empty()
        );
        let notices = state.apply([usage(96.0, now, reset)]).unwrap();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].key.kind, Kind::At95);
        fs::remove_dir_all(home).unwrap();
    }
}
