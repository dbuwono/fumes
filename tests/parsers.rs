use fumes::{
    claude, codex, opencode,
    state::{Reset, Window, WindowName},
};

#[test]
fn claude_reads_usage_and_tolerates_missing_fields() {
    let windows = claude::parse(include_str!("fixtures/claude.json")).unwrap();
    assert_eq!(windows[0].pct, Some(22.5));
    assert_eq!(windows[0].resets_at, Some(Reset::Timestamp(1_796_739_600)));
    assert_eq!(windows[1].pct, Some(62.0));

    let missing = claude::parse(r#"{"five_hour":{"utilization":10}}"#).unwrap();
    assert_eq!(missing[0].pct, Some(10.0));
    assert_eq!(missing[0].resets_at, None);
    assert_eq!(missing[1], Window::empty(WindowName::Week));
}

#[test]
fn codex_reads_both_reset_formats() {
    let windows = codex::parse(include_str!("fixtures/codex.json")).unwrap();
    assert_eq!(windows[0].pct, Some(40.0));
    assert_eq!(windows[0].resets_at, Some(Reset::Timestamp(1_796_748_000)));
    assert_eq!(windows[1].pct, Some(31.5));
    assert_eq!(windows[1].resets_at, Some(Reset::AfterSeconds(175_000)));
}

#[test]
fn codex_classifies_a_lone_weekly_window_in_primary() {
    let windows = codex::parse(
        r#"{"rate_limit":{"primary_window":{"used_percent":72,"limit_window_seconds":604800},"secondary_window":null}}"#,
    )
    .unwrap();
    assert_eq!(windows[0], Window::empty(WindowName::FiveHours));
    assert_eq!(windows[1].name, WindowName::Week);
    assert_eq!(windows[1].pct, Some(72.0));
    assert_eq!(windows[1].resets_at, None);

    let missing_length =
        codex::parse(r#"{"rate_limit":{"primary_window":{"used_percent":50}}}"#).unwrap();
    assert!(missing_length.iter().all(|window| window.pct.is_none()));
}

#[test]
fn opencode_reads_three_windows_and_hides_placeholder_reset() {
    let windows = opencode::parse(include_str!("fixtures/opencode.json")).unwrap();
    assert_eq!(windows[0].pct, Some(0.0));
    assert_eq!(windows[0].resets_at, None);
    assert_eq!(windows[1].pct, Some(12.0));
    assert!(matches!(windows[1].resets_at, Some(Reset::Timestamp(_))));
    assert_eq!(windows[2].name, WindowName::Month);
    assert_eq!(windows[2].pct, Some(8.5));

    let missing = opencode::parse(r#"{"usage":{"weekly":null}}"#).unwrap();
    assert!(missing.iter().all(|window| window.pct.is_none()));
}

#[test]
fn malformed_responses_are_errors() {
    assert!(claude::parse("{").is_err());
    assert!(codex::parse("null").is_err());
    assert!(opencode::parse("[]").is_err());
}
