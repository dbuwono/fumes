use crate::state::{ParseError, Window, WindowName, iso_reset, parse_object};

pub fn parse(body: &str) -> Result<Vec<Window>, ParseError> {
    let body = parse_object(body)?;
    let usage = &body["usage"];
    Ok([
        (WindowName::FiveHours, "rolling"),
        (WindowName::Week, "weekly"),
        (WindowName::Month, "monthly"),
    ]
    .into_iter()
    .map(|(name, key)| {
        let window = &usage[key];
        let mut reading =
            Window::from_fields(name, &window["percent"], iso_reset(&window["resetsAt"]));
        if name == WindowName::FiveHours && reading.pct == Some(0.0) {
            reading.resets_at = None;
        }
        reading
    })
    .collect())
}
