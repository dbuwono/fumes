use std::{
    collections::HashMap,
    thread,
    time::{Duration, Instant},
};

use time::{OffsetDateTime, PrimitiveDateTime, macros::format_description};
use ureq::{Agent, http::StatusCode};

use crate::{
    claude, codex,
    config::Config,
    creds::{Cache, Credential, CredentialError, Source},
    opencode,
    state::{ParseError, Window},
};

pub const POLL_INTERVAL: Duration = Duration::from_secs(300);
const STAGGER: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const USER_AGENT: &str = concat!("fumes/", env!("CARGO_PKG_VERSION"));

pub struct Usage {
    pub windows: Vec<Window>,
    pub note: Option<&'static str>,
    pub observed_at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollError {
    Credentials(CredentialError),
    RateLimited { retry_at: Option<i64> },
    Http(u16),
    Network,
    Schema,
}

pub type PollResult = (Source, Result<Usage, PollError>);
type ParsedUsage = (Vec<Window>, Option<&'static str>);

#[derive(Default)]
pub struct Fetcher {
    cache: Cache,
    cooldowns: HashMap<Source, (Instant, Duration)>,
}

impl Fetcher {
    pub fn poll(
        &mut self,
        config: &Config,
        sources: &[Source],
        mut on_result: impl FnMut(PollResult),
    ) {
        let agent: Agent = Agent::config_builder()
            .https_only(true)
            .proxy(None)
            .max_redirects(0)
            .max_idle_connections(0)
            .http_status_as_error(false)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .build()
            .into();
        let mut last_start: Option<Instant> = None;

        for &source in sources {
            if let Some(remaining) = self
                .cooldowns
                .get(&source)
                .and_then(|(since, delay)| delay.checked_sub(since.elapsed()))
            {
                on_result((source, Err(rate_limited(remaining))));
                continue;
            }
            self.cooldowns.remove(&source);

            let now = OffsetDateTime::now_utc();
            let credential = match self.cache.get(
                config,
                source,
                (now.unix_timestamp_nanos() / 1_000_000) as i64,
            ) {
                Ok(credential) => credential,
                Err(error) => {
                    on_result((source, Err(PollError::Credentials(error))));
                    continue;
                }
            };
            if let Some(start) = last_start {
                thread::sleep(STAGGER.saturating_sub(start.elapsed()));
            }
            last_start = Some(Instant::now());
            let response = request(&agent, source, credential);
            on_result((source, self.finish(source, response)));
        }
    }

    fn finish(
        &mut self,
        source: Source,
        response: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<Usage, PollError> {
        let mut response = response.map_err(|_| PollError::Network)?;
        match response.status() {
            StatusCode::UNAUTHORIZED => {
                self.cache.invalidate(source);
                return Err(PollError::Credentials(CredentialError::Expired));
            }
            StatusCode::TOO_MANY_REQUESTS => {
                let delay = retry_after(
                    response
                        .headers()
                        .get("retry-after")
                        .and_then(|value| value.to_str().ok()),
                    OffsetDateTime::now_utc(),
                );
                self.cooldowns.insert(source, (Instant::now(), delay));
                return Err(rate_limited(delay));
            }
            status if !status.is_success() => return Err(PollError::Http(status.as_u16())),
            _ => {}
        }

        let body = response
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_to_string()
            .map_err(|_| PollError::Network)?;
        let (windows, note) = parse_usage(source, &body).map_err(|_| PollError::Schema)?;
        if windows.iter().all(|window| window.pct.is_none()) {
            return Err(PollError::Schema);
        }

        Ok(Usage {
            windows,
            note,
            observed_at: OffsetDateTime::now_utc().unix_timestamp(),
        })
    }
}

fn rate_limited(remaining: Duration) -> PollError {
    let retry_at = time::Duration::try_from(remaining)
        .ok()
        .and_then(|delay| OffsetDateTime::now_utc().checked_add(delay))
        .map(OffsetDateTime::unix_timestamp);
    PollError::RateLimited { retry_at }
}

fn request(
    agent: &Agent,
    source: Source,
    credential: &Credential,
) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    let (url, user_agent) = match source {
        Source::Claude(_) => (
            "https://api.anthropic.com/api/oauth/usage",
            "claude-code/2.1.0",
        ),
        Source::Codex => ("https://chatgpt.com/backend-api/wham/usage", USER_AGENT),
        Source::OpenCode => ("https://opencode.ai/zen/go/v1/usage", USER_AGENT),
    };
    let mut request = agent
        .get(url)
        .header(
            "Authorization",
            format!("Bearer {}", credential.access_token),
        )
        .header("Accept", "application/json")
        .header("User-Agent", user_agent);
    match source {
        Source::Claude(_) => {
            request = request
                .header("Content-Type", "application/json")
                .header("anthropic-beta", "oauth-2025-04-20");
        }
        Source::Codex => {
            if let Some(account_id) = &credential.account_id {
                request = request.header("ChatGPT-Account-Id", account_id);
            }
        }
        Source::OpenCode => {}
    }
    request.call()
}

fn parse_usage(source: Source, body: &str) -> Result<ParsedUsage, ParseError> {
    match source {
        Source::Claude(_) => claude::parse(body).map(|windows| (windows, None)),
        Source::Codex => codex::parse_with_plan(body),
        Source::OpenCode => opencode::parse(body).map(|windows| (windows, None)),
    }
}

fn retry_after(header: Option<&str>, now: OffsetDateTime) -> Duration {
    let seconds = header
        .map(str::trim)
        .and_then(|value| {
            value.parse::<u64>().ok().or_else(|| {
                let date = PrimitiveDateTime::parse(
                    value,
                    format_description!("[weekday repr:short], [day] [month repr:short] [year] [hour]:[minute]:[second] GMT"),
                )
                .ok()?;
                (date.assume_utc() - now).try_into().ok().map(|delay: Duration| {
                    delay.as_secs() + u64::from(delay.subsec_nanos() > 0)
                })
            })
        })
        .map(Duration::from_secs)
        .unwrap_or(POLL_INTERVAL);
    seconds.max(POLL_INTERVAL)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn respects_retry_after_with_a_five_minute_floor() {
        let now = datetime!(2026-12-08 10:00 UTC);
        for header in [
            None,
            Some("invalid"),
            Some("10"),
            Some("Tue, 08 Dec 2026 09:00:00 GMT"),
        ] {
            assert_eq!(retry_after(header, now), POLL_INTERVAL);
        }
        assert_eq!(retry_after(Some("660"), now), Duration::from_secs(660));
        assert_eq!(
            retry_after(Some("Tue, 08 Dec 2026 10:10:00 GMT"), now),
            Duration::from_secs(600),
        );
    }
}
