//! How the system writes the time of day: with twelve hours and AM or PM, or
//! with twenty-four, as the user set it (on macOS, 24-hour time in System
//! Settings, else their region's custom).

/// Whether the system writes the time of day with twenty-four hours, or
/// `None` where it does not say (off macOS).
pub fn uses_24_hours() -> Option<bool> {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{ns_string, NSDateFormatter, NSLocale};
        // "j" asks the locale for its own hour format. Read each time, so a
        // change in System Settings counts at once.
        let format = NSDateFormatter::dateFormatFromTemplate_options_locale(
            ns_string!("j"),
            0,
            Some(&NSLocale::currentLocale()),
        )?;
        Some(!has_am_pm(&format.to_string()))
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Whether a time written by `pattern` (UTS #35) says which half of the day
/// it is in: AM or PM ("a", or "b" with its noon and midnight), or a part
/// of the day ("B"). Text between quotes is written as it stands, so a
/// letter in it is no field: French has "HH 'h'".
#[cfg(any(target_os = "macos", test))]
fn has_am_pm(pattern: &str) -> bool {
    // Every other piece is between quotes. A doubled quote, which writes
    // one, has an empty piece between: the pieces about it keep their turn.
    pattern
        .split('\'')
        .step_by(2)
        .any(|fields| fields.contains(['a', 'b', 'B']))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_hour_pattern_has_an_am_and_pm_only_outside_its_quotes() {
        for twelve in [
            "h a",
            "ah\u{6642}",
            "h\u{202F}a",
            "h b",
            "B h",
            "h 'h' a",
            "h ''a",
        ] {
            assert!(has_am_pm(twelve), "{twelve}");
        }
        for twenty_four in ["HH", "H", "HH 'h'", "HH 'Uhr'", "'a las' H", "H 'o''a'"] {
            assert!(!has_am_pm(twenty_four), "{twenty_four}");
        }
    }
}
