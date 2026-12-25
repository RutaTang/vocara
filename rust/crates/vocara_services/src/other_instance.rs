//! The Vocara that has the library open while this one was refused it (see
//! [`Persistence::open`](crate::persistence::Persistence::open)).

/// Brings the app that runs as process [pid] to the front, before this one
/// quits. Best-effort: macOS may refuse, and a build run outside an app
/// bundle is not known to it. Call it on the main thread. Off macOS there is
/// nothing to ask, and nothing to do.
pub fn bring_to_front(pid: u32) {
    #[cfg(target_os = "macos")]
    macos::bring_to_front(pid);
    #[cfg(not(target_os = "macos"))]
    let _ = pid;
}

#[cfg(target_os = "macos")]
mod macos {
    use objc2::{sel, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSApplicationActivationOptions, NSRunningApplication};
    use objc2_foundation::NSObjectProtocol;

    pub(super) fn bring_to_front(pid: u32) {
        let Ok(pid) = pid.try_into() else {
            return;
        };
        let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) else {
            return;
        };
        let options = NSApplicationActivationOptions::ActivateAllWindows;
        // From macOS 14 an app comes to the front only if the one in front
        // gives way to it.
        let gives_way = app.respondsToSelector(sel!(activateFromApplication:options:));
        match MainThreadMarker::new() {
            Some(main) if gives_way => {
                NSApplication::sharedApplication(main).yieldActivationToApplication(&app);
                let this = NSRunningApplication::currentApplication();
                app.activateFromApplication_options(&this, options);
            }
            _ => {
                app.activateWithOptions(options);
            }
        }
    }
}
