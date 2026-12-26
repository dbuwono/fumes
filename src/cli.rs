use fumes::{
    config::Config,
    creds::{Provider, Source},
    state::{Meter, State, WindowName},
};
use serde_json::{Value, json};
use time::OffsetDateTime;

const HELP: &str = "\
fumes: a menu bar meter for Claude Code, Codex, and OpenCode Go usage

Usage:
  fumes            open the menu bar app
  fumes --json     print the latest readings as JSON
  fumes best       print the config directory of the Claude account with the most room
  fumes --version  print the version

The commands print what the running app last read. They make no requests.";

/// A reading this close to its limit is not worth switching to.
const NEARLY_FULL: f64 = 95.0;

/// Runs a command line request and returns its exit code, or `None` to open the app.
pub fn run(args: &[String]) -> Option<i32> {
    let command = args.first()?.as_str();
    match command {
        "--help" | "-h" => println!("{HELP}"),
        "--version" | "-V" => println!("fumes {}", env!("CARGO_PKG_VERSION")),
        "--json" | "best" => {
            let Ok(config) = Config::load() else {
                eprintln!("fumes: could not load configuration");
                return Some(1);
            };
            let state = State::load(&config);
            let now = OffsetDateTime::now_utc().unix_timestamp();
            if command == "--json" {
                println!("{:#}", json(&config, &state.meters, now));
            } else if let Some(dir) =
                best(&state.meters, now).and_then(|index| config_dir(&config, &state.meters[index]))
            {
                println!("{dir}");
            } else {
                eprintln!("fumes: no Claude usage read yet; open fumes first");
                return Some(1);
            }
        }
        _ => return None,
    }
    Some(0)
}

fn config_dir(config: &Config, meter: &Meter) -> Option<String> {
    let Source::Claude(index) = meter.source else {
        return None;
    };
    let dir = config.claude_dir(config.claude_accounts.get(index)?);
    Some(dir.to_string_lossy().into_owned())
}

/// The share of a window in use now; a window whose reset has passed is empty again.
fn in_use(meter: &Meter, window: WindowName, now: i64) -> f64 {
    let reading = meter.reading(window);
    match reading.resets_at {
        Some(reset) if reset <= now => 0.0,
        _ => reading.pct.unwrap_or(0.0),
    }
}

/// The Claude account to use next: not nearly full, then least of the week used.
pub fn best(meters: &[Meter], now: i64) -> Option<usize> {
    let rank = |meter: &Meter| {
        let session = in_use(meter, WindowName::FiveHours, now);
        let weekly = in_use(meter, WindowName::Week, now);
        (session.max(weekly) >= NEARLY_FULL, weekly, session)
    };
    meters
        .iter()
        .enumerate()
        .filter(|(_, meter)| {
            meter.source.provider() == Provider::Claude && meter.age(now).is_some()
        })
        .min_by(|(_, a), (_, b)| rank(a).partial_cmp(&rank(b)).expect("finite percentages"))
        .map(|(index, _)| index)
}

fn json(config: &Config, meters: &[Meter], now: i64) -> Value {
    let window = |meter: &Meter, name| {
        let reading = meter.reading(name);
        reading
            .pct
            .map(|percent| json!({ "percent": percent, "resets_at": reading.resets_at }))
    };
    let best = best(meters, now);
    let accounts: Vec<_> = meters
        .iter()
        .enumerate()
        .map(|(index, meter)| {
            json!({
                "provider": meter.source.provider().name().to_lowercase(),
                "label": meter.tab_label(),
                "config_dir": config_dir(config, meter),
                "best": best == Some(index),
                "updated_at": meter.age(now).map(|age| now - age),
                "session": window(meter, WindowName::FiveHours),
                "weekly": window(meter, WindowName::Week),
                "monthly": window(meter, WindowName::Month),
            })
        })
        .collect();
    json!({ "accounts": accounts })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use fumes::{
        fetch::Usage,
        state::{Reset, Window},
    };

    use super::*;

    #[test]
    fn best_skips_nearly_full_accounts_and_forgets_windows_that_reset() {
        let home = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("test-cli-{}", std::process::id()));
        let config_path = home.join(".config/fumes/config.toml");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        let accounts = ["a", "b", "c"].map(|name| {
            format!("[[claude]]\nlabel = \"{name}\"\nconfig_dir = \"~/.claude-{name}\"\n")
        });
        std::fs::write(&config_path, accounts.concat()).unwrap();
        let config = Config::from_home(&home, false, None).unwrap();
        let mut state = State::load(&config);
        let now = 1_800_000_000;
        assert_eq!(best(&state.meters, now), None);

        let usage = |index, session, session_reset, weekly| {
            let window = |name, pct, reset| Window {
                name,
                pct: Some(pct),
                resets_at: Some(Reset::Timestamp(reset)),
            };
            (
                Source::Claude(index),
                Ok(Usage {
                    windows: vec![
                        window(WindowName::FiveHours, session, session_reset),
                        window(WindowName::Week, weekly, now + 90_000),
                    ],
                    note: None,
                    observed_at: now - 60,
                }),
            )
        };
        state
            .apply([
                // Least of the week used, but its session is nearly gone.
                usage(0, 97.0, now + 600, 10.0),
                usage(1, 20.0, now + 600, 40.0),
                // Its full session ended a minute ago, so only the week counts.
                usage(2, 100.0, now - 60, 30.0),
            ])
            .unwrap();
        assert_eq!(best(&state.meters, now), Some(2));
        let report = json(&config, &state.meters, now);
        assert_eq!(report["accounts"][2]["best"], true);
        assert_eq!(report["accounts"][1]["weekly"]["percent"], 40.0);
        assert!(
            report["accounts"][2]["config_dir"]
                .as_str()
                .unwrap()
                .ends_with(".claude-c")
        );
        assert!(report["accounts"][3]["session"].is_null());
        std::fs::remove_dir_all(home).unwrap();
    }
}
