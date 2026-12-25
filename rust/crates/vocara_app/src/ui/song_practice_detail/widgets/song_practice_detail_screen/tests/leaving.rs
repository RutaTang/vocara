//! The page leaving: what it does stops at once, what it shows stays until
//! it has slid out (`Screen::let_go`).

use super::at_rest::{one_of_everything, row};
use super::*;
use crate::ui::core::widgets::slide::inert;
use crate::ui::redrawn::Picture;

const SIZE: Size = Size::new(1440.0, 900.0);

/// The page with its take's lanes out and `tab` in the dock.
fn showing(tab: DockTab) -> Harness {
    let mut h = Harness::open(Setup {
        practice: one_of_everything(),
        analyses: true,
        ..Setup::default()
    });
    h.send(row(track_row::Message::Select));
    h.send(row(track_row::Message::ToggleExpand));
    h.send(Message::Dock(bottom_dock::Message::ShowDockTab(tab)));
    h.settle();
    h
}

// The page let go of its analyses as Back was pressed: its chart turned into
// "Analysis is available for recorded takes (WAV)…" for as long as it slid
// out. And all its buttons went grey, as the slide told them of no frame.
#[test]
fn the_page_slides_out_with_its_analyses_up() {
    for tab in [
        DockTab::AnalysisSummary,
        DockTab::Spectrogram,
        DockTab::Pitch,
        DockTab::Range,
        DockTab::VocalTract,
    ] {
        let mut h = showing(tab);
        let at = Instant::now();
        let picture = |h: &Harness| Picture::of(h.screen.view(), SIZE, at);
        let before = picture(&h);
        h.screen.dispose(&h.services);
        let leaving = Picture::of(inert(h.screen.view()), SIZE, at);
        assert_eq!(before.unlike(&leaving), None, "{tab:?}");
        assert!(!h.vm().analysis().has_let_go());

        h.screen.let_go();
        assert!(h.vm().analysis().has_let_go());
        assert_ne!(before.unlike(&picture(&h)), None, "{tab:?}: not a chart");
    }
}
