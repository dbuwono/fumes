use crate::state::{ParseError, Reset, Window, WindowName, parse_object};

pub fn parse(body: &str) -> Result<Vec<Window>, ParseError> {
    parse_with_plan(body).map(|(windows, _)| windows)
}

pub(crate) fn parse_with_plan(
    body: &str,
) -> Result<(Vec<Window>, Option<&'static str>), ParseError> {
    let usage = parse_object(body)?;
    let limits = usage
        .get("rate_limit")
        .filter(|value| value.is_object())
        .unwrap_or(&usage["rate_limits"]);
    let mut windows = vec![
        Window::empty(WindowName::FiveHours),
        Window::empty(WindowName::Week),
    ];

    for key in ["primary_window", "secondary_window"] {
        let window = &limits[key];
        let index = match window["limit_window_seconds"].as_u64() {
            Some(18_000) => 0,
            Some(604_800) => 1,
            _ => continue,
        };
        let reset = window["reset_at"]
            .as_i64()
            .map(Reset::Timestamp)
            .or_else(|| {
                window["reset_after_seconds"]
                    .as_i64()
                    .filter(|seconds| *seconds >= 0)
                    .map(Reset::AfterSeconds)
            });
        let reading = Window::from_fields(windows[index].name, &window["used_percent"], reset);
        if windows[index].pct.is_none() {
            windows[index] = reading;
        }
    }

    let plan = match usage["plan_type"].as_str() {
        Some("free") => Some("Free"),
        Some("plus") => Some("Plus"),
        Some("pro") => Some("Pro"),
        Some("team") => Some("Team"),
        Some("business") => Some("Business"),
        Some("enterprise") => Some("Enterprise"),
        Some("edu") => Some("Edu"),
        _ => None,
    };
    Ok((windows, plan))
}

#[cfg(test)]
mod tests {
    use super::parse_with_plan;

    #[test]
    fn reads_plan() {
        let (_, plan) = parse_with_plan(include_str!("../tests/fixtures/codex.json")).unwrap();
        assert_eq!(plan, Some("Plus"));
    }
}
