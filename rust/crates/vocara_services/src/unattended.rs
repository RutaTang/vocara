//! Whether nobody is there to answer what macOS asks: its file panels and its
//! question for the microphone. The app's tests press every button there is,
//! and nothing runs the main thread's loop under them, so on a Mac each panel
//! would hold its test for good. Elsewhere rfd finds no way to show one, which
//! is a cancel, and there is nothing to ask for the microphone.
//!
//! Nor is anybody there to hear or to sing: a press of REC would record on
//! until the test ended, and its start waits for the page's answer, which a
//! test that runs each of the page's tasks to its end never gives.

use std::sync::atomic::{AtomicBool, Ordering};

static UNATTENDED: AtomicBool = AtomicBool::new(false);

/// From now on every file panel is cancelled, unless a
/// [`FakeFilePanels`](crate::file_panels::fake::FakeFilePanels) answers it,
/// the microphone is allowed, with nobody asked, and an audio engine made
/// finds no device to open, as on a machine without one. For tests: the app
/// never says so.
pub fn declare() {
    UNATTENDED.store(true, Ordering::Relaxed);
}

pub(crate) fn declared() -> bool {
    UNATTENDED.load(Ordering::Relaxed)
}
