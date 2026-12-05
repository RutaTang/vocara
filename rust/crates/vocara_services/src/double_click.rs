//! The system's double-click interval: how far apart a double click's two
//! clicks may come, as the user set it (on macOS, the double-click speed in
//! System Settings, 0.5 s unless changed).

use std::time::Duration;

/// The system's double-click interval, or `None` where it does not say
/// (off macOS).
pub fn interval() -> Option<Duration> {
    #[cfg(target_os = "macos")]
    {
        // `NSEvent.doubleClickInterval`, in seconds: read each time, so a
        // change in System Settings counts at once, as AppKit's own clicks
        // follow it.
        Duration::try_from_secs_f64(objc2_app_kit::NSEvent::doubleClickInterval()).ok()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}
