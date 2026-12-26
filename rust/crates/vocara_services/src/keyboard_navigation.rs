//! Whether Tab moves the keyboard to every control, as the user set it: on
//! macOS "Keyboard navigation" in System Settings, Keyboard (System
//! Preferences' "Use keyboard navigation to move focus between controls"),
//! which is off on a new Mac; Tab then goes between text fields alone, in
//! every app.

/// The setting as it is now. On where the system has none (off macOS), and
/// off the main thread, where AppKit is not to be asked (a test's).
pub fn enabled() -> bool {
    #[cfg(target_os = "macos")]
    {
        // Asked each time, so a change in System Settings counts once the
        // app comes to the front again.
        objc2::MainThreadMarker::new().is_none_or(|main| {
            objc2_app_kit::NSApplication::sharedApplication(main).isFullKeyboardAccessEnabled()
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}
