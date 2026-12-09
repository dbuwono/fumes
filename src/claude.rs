use crate::state::{ParseError, Window, WindowName, iso_reset, parse_object};

pub fn parse(body: &str) -> Result<Vec<Window>, ParseError> {
    let usage = parse_object(body)?;
    Ok([
        (WindowName::FiveHours, "five_hour"),
        (WindowName::Week, "seven_day"),
    ]
    .into_iter()
    .map(|(name, key)| {
        let window = &usage[key];
        Window::from_fields(
            name,
            &window["utilization"],
            iso_reset(&window["resets_at"]),
        )
    })
    .collect())
}
