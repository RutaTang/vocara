//! Vocara (port of `main.dart`): attaches the diagnostics log, then runs the
//! iced app with the library open and the quit hooks.
//!
//! What `main.dart` did and where it went (and the one step it never had:
//! [`app::settle_storage`], carrying the library out of the App Sandbox
//! container releases up to 0.3.0 kept it in):
//! - the exit guard and the window-close guard → the app's quit guard
//!   (`app::quit`), on the window's close request and on the quits macOS
//!   sends through `NSApplication.terminate:` (Cmd+Q, the app-menu Quit, a
//!   Dock quit, logout), which the Runner's `AppDelegate` held for it →
//!   `vocara_services::quit_request`, installed below;
//! - `DiagnosticsLog.attachGlobalHooks` → [`app::attach_diagnostics`] (the
//!   log bound to the library folder on disk; every uncaught panic is
//!   logged, then the default hook runs);
//! - `MediaKit.ensureInitialized` → nothing: the technique screens' players
//!   are AVFoundation's, which need no global setup;
//! - the Runner's launch-time microphone request (`AppDelegate.swift`) → the
//!   request below;
//! - the frameless window, its title and the prevented close →
//!   `app::window_settings` and `App::title`;
//! - `Persistence.open` with its refusals and failures → the app's boot
//!   (`app::library`), with the fatal windows;
//! - the reveal-after-first-frame channel → iced shows the window once its
//!   first UI is built;
//! - the Runner's menu bar (`MainMenu.xib`) → `vocara_services::app_menu`,
//!   installed when the window opens;
//! - the Runner's `AppDelegate.applicationSupportsSecureRestorableState` →
//!   `vocara_services::restorable_state`, declared below on whatever
//!   delegate winit sets.

use std::sync::Arc;
use std::time::Duration;

use vocara_app::app::{self, library, quit, Boot};
use vocara_model::diagnostics::DiagnosticsLog;
use vocara_services::playback_engine_factory::let_engines_stop;

/// How long the exit waits for the audio engine to stop.
const ENGINES_STOP_WITHIN: Duration = Duration::from_secs(1);

fn main() -> iced::Result {
    // Started by an update's swap helper, once Vocara has quit, only to put
    // the new version in this one's place: nothing of the app runs, which
    // would open a library the relaunched Vocara is about to.
    if let Some(status) = vocara_services::self_update::install::exchange_if_asked() {
        std::process::exit(status);
    }

    // Where the data lives, before anything resolves it: a library a
    // sandboxed release left in its App Sandbox container moves out of it
    // (or, when it cannot, the app is rooted there for this launch).
    app::settle_storage();

    // Diagnostics next: from here on, every entry is appended to the
    // rotating on-disk log and every uncaught panic is logged (then handed to
    // the default hook), so a field failure leaves a trace the export can
    // bundle.
    app::attach_diagnostics();

    // Ask for the microphone at launch, as the Runner did: raw CoreAudio
    // capture never prompts and is fed silence without the grant, so the
    // prompt (or an existing grant) is settled before any capture starts.
    // The request blocks on the user's answer, so it runs off the UI thread;
    // the mic actions ask again (and report a refusal) when they start.
    std::thread::spawn(|| {
        let _ = vocara_services::mic_permission::request();
    });

    // Cmd+Q, the app-menu Quit, a Dock quit and logout go through
    // NSApplication.terminate:, which never reaches the window's close
    // request: route them to the quit guard too, before AppKit could end the
    // process with a recording or a save still in flight.
    vocara_services::quit_request::intercept();

    // Answer AppKit's launch-time question about secure restorable state,
    // as the Runner's AppDelegate did (macOS 14+ warns otherwise). The
    // delegate is winit's, set as the event loop is created inside
    // `app::run`: hook `setDelegate:` before that.
    vocara_services::restorable_state::declare_secure();

    let boot = Boot::from_env(library::open_library, Arc::new(quit::ServiceQuitHooks));
    let ran = app::run(boot);
    // The last page's audio engine stops on a thread of its own; the process
    // waits for it, within what the exit watchdog leaves.
    if !let_engines_stop(ENGINES_STOP_WITHIN) {
        DiagnosticsLog::instance().log("quit", "the audio engine was still stopping");
        DiagnosticsLog::instance().flush();
    }
    ran
}
