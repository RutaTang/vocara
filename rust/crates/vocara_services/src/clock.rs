//! How the system writes the time of day: with twelve hours and AM or PM, or
//! with twenty-four, as the user set it (on macOS, 24-hour time in System
//! Settings, else their region's custom).

/// Whether the system writes the time of day with twenty-four hours, or
/// `None` where it does not say (off macOS).
pub fn uses_24_hours() -> Option<bool> {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{ns_string, NSDateFormatter, NSLocale};
        // "j" asks the locale for its own hour format; one with an "a" in it
        // has an AM and PM. Read each time, so a change in System Settings
        // counts at once.
        let format = NSDateFormatter::dateFormatFromTemplate_options_locale(
            ns_string!("j"),
            0,
            Some(&NSLocale::currentLocale()),
        )?;
        Some(!format.to_string().contains('a'))
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}
