//! With nobody there ([`unattended::declare`], which is the whole process's,
//! so these are in one of their own): what would wait for somebody does not.
//! The app's tests that press every button waited for good on a Mac.

use vocara_services::engine::{self, EngineError};
use vocara_services::file_panels::FileDialog;
use vocara_services::playback_engine::PlaybackEngine;
use vocara_services::{mic_permission, playback_engine_factory, unattended};

#[test]
fn with_nobody_there_nothing_waits_for_an_answer() {
    unattended::declare();
    assert_eq!(FileDialog::new().save_file(), None);
    assert!(mic_permission::request());
}

/// Nor is an audio device opened, where there is one (`device`): the app is
/// silent, as without one.
#[test]
fn with_nobody_there_no_audio_device_is_opened() {
    unattended::declare();
    let refused = engine::create().map(|_| ()).expect_err("no device");
    assert!(matches!(refused, EngineError::Unavailable), "{refused}");
    let engine = playback_engine_factory::create_playback_engine();
    assert!(!engine.is_available());
    engine.dispose();
}
