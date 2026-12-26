//! The inspector's tests: `left_panel_test.dart` — the channel-strip
//! footer's aux sends, output routing, pan, fader and mute/solo for a
//! selected take AND for a selected bus, through the same widgets but
//! different view-model methods; the short-inspector fallback; the metrics
//! heal; fresh state for another channel — plus the voice summary and the
//! pure parts.
//!
//! Two things are worth pinning here. First the DISPATCH: a bus and a take
//! share this UI and must never reach each other's methods. Second the send
//! menus' OFFER SETS: "add" must not offer a bus a slot already feeds, and
//! "retarget" must offer the slot's own current target plus the unused ones.
//! Two sends into one bus feed it twice, so the bus hears the sum and
//! neither fader reads what you hear — the view model refuses that, and
//! this is the half of the guard the user actually sees.
//!
//! The panel is driven on a [`LiveUi`], which keeps widget state from one
//! view to the next as the app does: the screen opens a menu by rebuilding
//! the panel with it open.

use std::f64::consts::PI;

use iced::{Settings, Size};
use iced_test::selector::Candidate;
use vocara_model::models::audio_fx::TrackFx;
use vocara_model::models::audio_track::AudioTrackKind;
use vocara_model::models::voice_metrics::{
    analyze_voice_profile, compute_ltas, VoiceProfileOptions,
};
use vocara_model::util::dart_num::pow_f64;
use vocara_services::audio_dsp::{compute_voice_metrics_and_spectrogram, AnalysisParams};

use super::*;
use crate::ui::core::theme;
use crate::ui::core::widgets::pan_zoom::testing as pan_zoom;
use crate::ui::core::widgets::studio_controls::studio_fader;
use crate::ui::song_practice_detail::widgets::live_ui::{move_to, press, release, LiveUi};
use crate::ui::song_practice_detail::widgets::track_context_menu::{MAIN_OUTPUT, UNFED_BUS};

/// The inspector pins its footer only above a minimum height: a real
/// window, so these tests exercise the pinned layout the app ships.
const WINDOW: Size = Size {
    width: 1440.0,
    height: 1200.0,
};

/// The least height of a body that a strip with nothing to send to fits, and
/// how much taller the rows of a send make it.
const NO_SENDS_FIT: f32 = IDENTITY_HEIGHT
    + (HAIRLINE_HEIGHT + 2.0 * ROUTING_PADDING + height::CONTROL)
    + FOOTER_HEIGHT
    + MIN_FX_HEIGHT;
const SEND_ROW: f32 = height::CONTROL + ROUTING_SPACING;

/// The strip's content width: the panel less its 1 px right border.
const CONTENT_W: f32 = PANEL_WIDTH - 1.0;

fn id(m: Message) -> Message {
    m
}

fn vocal(id: &str) -> AudioTrack {
    AudioTrack::new(
        id,
        AudioTrackKind::Vocal,
        "Take 1",
        DateTime::utc_ymd(2026, 1, 1),
    )
    .with_audio("/x.wav", 0, 5000, Vec::new())
}

fn with_sends(mut t: AudioTrack, buses: &[&str]) -> AudioTrack {
    t.sends = buses.iter().map(|b| TrackSend::new(*b, 0.0)).collect();
    t
}

fn bus(id: &str, name: &str) -> Arc<FxBus> {
    Arc::new(FxBus::new(id, name, TrackFx::flat()))
}

/// What the panel is pumped with (`_FakeVm`).
struct Vm {
    track: Option<AudioTrack>,
    bus: Option<Arc<FxBus>>,
    buses: Vec<Arc<FxBus>>,
    takes: Vec<Arc<AudioTrack>>,
    open_menu: Option<InspectorMenu>,
    /// The panel's height: the window's when `None`.
    height: Option<f32>,
}

impl Vm {
    fn new() -> Self {
        Vm {
            track: None,
            bus: None,
            buses: Vec::new(),
            takes: Vec::new(),
            open_menu: None,
            height: None,
        }
    }

    fn track(mut self, t: AudioTrack) -> Self {
        self.track = Some(t);
        self
    }

    fn bus(mut self, b: Arc<FxBus>) -> Self {
        self.bus = Some(b);
        self
    }

    fn buses(mut self, buses: Vec<Arc<FxBus>>) -> Self {
        self.buses = buses;
        self
    }

    fn height(mut self, h: f32) -> Self {
        self.height = Some(h);
        self
    }

    fn inspector(&self) -> Inspector<'_> {
        Inspector {
            open: true,
            selected_track: self.track.as_ref(),
            missing: false,
            recorded_into: false,
            selected_bus: self.bus.as_deref(),
            fx_buses: &self.buses,
            takes: &self.takes,
            supports_effects: true,
            active_interpretation: Some("Interpretation 1"),
            open_menu: self.open_menu.as_ref(),
        }
    }

    /// The panel at the window's top-left, with an empty FX slot.
    fn view(&self) -> Element<'_, Message> {
        self.view_with(|scrolls| {
            Space::new()
                .width(Length::Fill)
                .height(fx_height(scrolls))
                .into()
        })
    }

    fn view_with<'a>(
        &'a self,
        fx: impl Fn(bool) -> Element<'a, Message> + 'a,
    ) -> Element<'a, Message> {
        let panel = left_panel(self.inspector(), fx, id);
        container(panel)
            .height(self.height.map_or(Length::Fill, Length::Fixed))
            .into()
    }
}

/// How tall an FX panel stands: as its room is where its list scrolls by
/// itself, else (in a strip that scrolls) as its list.
fn fx_height(scrolls: bool) -> Length {
    if scrolls {
        Length::Fill
    } else {
        Length::Fixed(400.0)
    }
}

/// Every text on screen: its content, bounds and visible bounds.
fn texts(
    ui: &mut LiveUi,
    view: Element<'_, Message>,
) -> Vec<(String, Rectangle, Option<Rectangle>)> {
    let mut found = Vec::new();
    let _ = ui.find(view, |candidate: Candidate<'_>| {
        if let Candidate::Text {
            content,
            bounds,
            visible_bounds,
            ..
        } = candidate
        {
            found.push((content.to_string(), bounds, visible_bounds));
        }
        None::<()>
    });
    found
}

fn count(ui: &mut LiveUi, vm: &Vm, label: &str) -> usize {
    texts(ui, vm.view())
        .iter()
        .filter(|(c, _, _)| c == label)
        .count()
}

/// The bounds of the `nth` text reading `label`.
fn nth(ui: &mut LiveUi, vm: &Vm, label: &str, nth: usize) -> Rectangle {
    texts(ui, vm.view())
        .into_iter()
        .filter(|(c, _, _)| c == label)
        .nth(nth)
        .unwrap_or_else(|| panic!("{label} #{nth} is not on screen"))
        .1
}

fn bounds(ui: &mut LiveUi, vm: &Vm, label: &str) -> Rectangle {
    nth(ui, vm, label, 0)
}

/// A click on the `nth` text reading `label`.
fn tap_nth(ui: &mut LiveUi, vm: &Vm, label: &str, n: usize) -> Vec<Message> {
    let at = nth(ui, vm, label, n).center();
    ui.point_at(at);
    ui.run(vm.view(), iced_test::simulator::click())
}

fn tap(ui: &mut LiveUi, vm: &Vm, label: &str) -> Vec<Message> {
    tap_nth(ui, vm, label, 0)
}

fn ui() -> LiveUi {
    LiveUi::new(WINDOW)
}

/// Whether the strip's scroll view has more than it shows.
fn scrolls(ui: &mut LiveUi, vm: &Vm) -> bool {
    let mut found = false;
    let _ = ui.find(vm.view(), |candidate: Candidate<'_>| {
        if let Candidate::Scrollable {
            bounds,
            content_bounds,
            ..
        } = candidate
        {
            found |= content_bounds.height > bounds.height + 0.01;
        }
        None::<()>
    });
    found
}

// ------------------------------------------------------- left_panel_test.dart

#[test]
fn nothing_selected_shows_the_empty_state() {
    let vm = Vm::new();
    assert_eq!(
        count(&mut ui(), &vm, "Select a take or bus to inspect it."),
        1
    );
}

// A short window with the dock open (or dragged tall) leaves the inspector a
// sliver of height. The take strip scrolls there; the bus strip kept its
// pinned layout, overflowed, and pushed its fader, mute/solo and pan under
// the dock where nothing could reach them.
fn scroll_to_m_and_tap(vm: &Vm) -> Vec<Message> {
    let mut ui = ui();
    assert!(scrolls(&mut ui, vm), "a short strip scrolls");
    ui.point_at(Point::new(100.0, 100.0));
    assert!(ui.run(vm.view(), [wheel(-100.0)]).is_empty());
    let (_, _, visible) = texts(&mut ui, vm.view())
        .into_iter()
        .find(|(c, _, _)| c == "M")
        .expect("M is on the strip");
    let visible = visible.expect("scrolled into view");
    ui.point_at(visible.center());
    ui.run(vm.view(), iced_test::simulator::click())
}

#[test]
fn a_short_bus_strip_scrolls_instead_of_overflowing() {
    let buses = vec![bus("a", "Reverb"), bus("b", "Delay")];
    let vm = Vm::new().bus(buses[0].clone()).buses(buses).height(200.0);
    assert_eq!(
        scroll_to_m_and_tap(&vm),
        vec![Message::ToggleBusMute("a".into())]
    );
}

#[test]
fn a_short_take_strip_scrolls_too() {
    let vm = Vm::new()
        .track(vocal("t1"))
        .buses(vec![bus("a", "Reverb")])
        .height(200.0);
    assert_eq!(
        scroll_to_m_and_tap(&vm),
        vec![Message::ToggleMute("t1".into())]
    );
}

// Short, the strip scrolls above its footer and Output, pinned whole under
// it; at 1100 x 720 with the mixer open all of it scrolled, and they lay
// under the fold. Too short to leave the rest any room, all of it scrolls.
#[test]
fn a_short_strip_pins_its_footer_and_output_under_the_rest() {
    let body = |vm: &Vm| vm.height.expect("a height") - HEADER_HEIGHT;
    for vm in [
        Vm::new().track(vocal("t1")).buses(vec![bus("a", "Reverb")]),
        Vm::new()
            .bus(bus("a", "Reverb"))
            .buses(vec![bus("a", "Reverb"), bus("b", "Delay")]),
    ] {
        let vm = vm.height(HEADER_HEIGHT + MIN_FOOTER_PINNED_HEIGHT);
        let mut ui = ui();
        assert!(scrolls(&mut ui, &vm));
        for label in ["M", "Output"] {
            let (_, whole, seen) = texts(&mut ui, vm.view())
                .into_iter()
                .find(|(c, _, _)| c == label)
                .unwrap_or_else(|| panic!("{label} on the strip"));
            let seen = seen.unwrap_or_else(|| panic!("{label} in sight"));
            assert!(
                (seen.height - whole.height).abs() < 0.01,
                "{label} whole at {}: {seen:?} of {whole:?}",
                body(&vm)
            );
        }
        let m = bounds(&mut ui, &vm, "M");
        assert!(
            m.y > HEADER_HEIGHT + MIN_FOOTER_PINNED_HEIGHT - 40.0,
            "{m:?}"
        );
        // Shorter, the footer scrolls with the rest.
        let vm = vm.height(HEADER_HEIGHT + MIN_FOOTER_PINNED_HEIGHT - 1.0);
        let (_, _, seen) = texts(&mut ui, vm.view())
            .into_iter()
            .find(|(c, _, _)| c == "M")
            .expect("M on the strip");
        assert!(seen.is_none(), "under the fold at {}", body(&vm));
    }
}

#[test]
fn a_tall_strip_pins_its_footer() {
    let vm = Vm::new().track(vocal("t1")).buses(vec![bus("a", "Reverb")]);
    let mut ui = ui();
    assert!(!scrolls(&mut ui, &vm));
    // The footer sits at the bottom of the window-tall panel.
    let m = bounds(&mut ui, &vm, "M");
    assert!(m.y > WINDOW.height - 120.0, "{m:?}");
}

// Pinned in a short strip, Output stood 21 px under the sends it follows, 8
// in a tall one; where the short strip had room to spare, further still: up
// to 61 px under the FX list, in a song with no bus to send to.
#[test]
fn output_stands_as_far_under_what_it_follows_in_a_short_strip_as_in_a_tall_one() {
    let buses = || vec![bus("a", "Reverb"), bus("b", "Delay")];
    let sending = |sends: &[&str]| {
        Vm::new()
            .track(with_sends(vocal("t1"), sends))
            .buses(buses())
    };
    let lone = bus("a", "Reverb");
    // The FX panel, a line at its bottom.
    fn fx<'a>(scrolls: bool) -> Element<'a, Message> {
        container(studio_text("Last effect"))
            .width(Length::Fill)
            .height(fx_height(scrolls))
            .align_y(Vertical::Bottom)
            .into()
    }
    for (mut vm, last) in [
        // An empty slot, a send and an empty slot, two sends.
        (sending(&[]), "None"),
        (sending(&["a"]), "None"),
        (sending(&["a", "b"]), "Delay"),
        (Vm::new().bus(bus("c", "Room")).buses(buses()), "None"),
        // Output alone: in a song with no bus, and on its only bus.
        (Vm::new().track(vocal("t1")), "Last effect"),
        (
            Vm::new().bus(Arc::clone(&lone)).buses(vec![lone]),
            "Last effect",
        ),
    ] {
        let mut gap = |height: f32| {
            vm.height = Some(HEADER_HEIGHT + height);
            let mut ui = ui();
            // To the end of what scrolls above it.
            ui.point_at(Point::new(100.0, HEADER_HEIGHT + 20.0));
            ui.run(vm.view_with(fx), [wheel(-100.0)]);
            let texts = texts(&mut ui, vm.view_with(fx));
            let seen = |label: &str| {
                let last = texts.iter().rfind(|(c, _, _)| c == label);
                let (_, _, seen) = last.unwrap_or_else(|| panic!("{label} on the strip"));
                seen.unwrap_or_else(|| panic!("{label} in sight at {height}"))
            };
            seen("Output").y - (seen(last).y + seen(last).height)
        };
        // Three rows of sends fit there; without any a strip is short below.
        let tall = gap(NO_SENDS_FIT + 3.0 * SEND_ROW);
        for height in [
            NO_SENDS_FIT - 1.0,
            NO_SENDS_FIT - 16.0,
            200.0,
            MIN_FOOTER_PINNED_HEIGHT,
        ] {
            assert_eq!(gap(height), tall, "{last} at {height}");
        }
    }
}

// A short strip kept a backing's note in a box 120 px tall over a blank
// band, and the note jumped as the strip grew tall.
#[test]
fn a_backings_note_stands_in_the_middle_of_its_room_in_a_short_strip_too() {
    let mut backing = vocal("acc");
    backing.kind = AudioTrackKind::Accompaniment;
    let mut vm = Vm::new().track(backing);
    let mut note = |height: f32| {
        vm.height = Some(HEADER_HEIGHT + height);
        bounds(&mut ui(), &vm, NO_EFFECTS).y
    };
    let fits = IDENTITY_HEIGHT + IDENTITY_END + FOOTER_HEIGHT + MIN_FX_HEIGHT;
    let tall = note(fits);
    for shorter in [1.0, 10.0, MIN_FX_HEIGHT - DRY_HEIGHT] {
        let height = fits - shorter;
        assert_eq!(note(height), tall - shorter / 2.0, "at {height}");
    }
}

// Each layout had a scroll view of its own, or none: a window dragged
// across the height where the strip starts to scroll, or where its footer
// does, and back, threw its scroll position away, and the FX list's.
#[test]
fn the_strip_keeps_its_scroll_position_as_its_layout_changes() {
    let take = |body: f32| {
        Vm::new()
            .track(vocal("t1"))
            .buses(vec![bus("a", "Reverb")])
            .height(HEADER_HEIGHT + body)
    };
    // An FX list longer than its room, which scrolls in it, or lies whole in
    // a strip that scrolls.
    fn fx<'a>(scrolls: bool) -> Element<'a, Message> {
        let list = iced::widget::column![studio_text("First effect"), Space::new().height(2000)];
        scrollable(list)
            .width(Length::Fill)
            .height(if scrolls {
                Length::Fill
            } else {
                Length::Shrink
            })
            .into()
    }
    let turn = |ui: &mut LiveUi, body: f32, lines: f32| {
        let vm = take(body);
        ui.run(vm.view_with(fx), [wheel(lines)]);
    };
    let y = |ui: &mut LiveUi, body: f32, label: &str| {
        let vm = take(body);
        let (_, whole, seen) = texts(ui, vm.view_with(fx))
            .into_iter()
            .find(|(c, _, _)| c == label)
            .expect("on the strip");
        // As drawn: a text's bounds are where it would be, unscrolled.
        seen.map(|seen| (whole.y, seen.y, seen.height))
    };
    // It has an empty send slot.
    let fits = NO_SENDS_FIT + SEND_ROW;
    let short = fits - 60.0;
    let mut ui = LiveUi::new(WINDOW);
    let at_first = y(&mut ui, short, "Take 1").expect("at the top");
    // Over the identity block: the strip, not the list.
    ui.point_at(Point::new(100.0, HEADER_HEIGHT + 20.0));
    turn(&mut ui, short, -1.0);
    let scrolled = y(&mut ui, short, "First effect");
    assert_ne!(y(&mut ui, short, "Take 1"), Some(at_first), "scrolled");
    // Tall, with nothing to scroll, and back; then too short for its footer,
    // and back.
    for other in [fits + 100.0, MIN_FOOTER_PINNED_HEIGHT - 10.0] {
        let _ = y(&mut ui, other, "Take 1");
        assert_eq!(y(&mut ui, short, "First effect"), scrolled, "from {other}");
    }
    // The FX list's own, from a tall strip to a short one, where the strip
    // alone scrolls, and back.
    let tall = fits + 100.0;
    let mut ui = LiveUi::new(WINDOW);
    assert!(y(&mut ui, tall, "First effect").is_some());
    ui.point_at(Point::new(100.0, HEADER_HEIGHT + 150.0));
    turn(&mut ui, tall, -5.0);
    assert_eq!(y(&mut ui, tall, "First effect"), None, "scrolled out");
    assert!(y(&mut ui, short, "First effect").is_some());
    assert_eq!(y(&mut ui, tall, "First effect"), None, "still");
    // The place the list keeps for the tall strip takes no swipe from the
    // short one.
    let still = y(&mut ui, short, "First effect");
    let swipe = pan_zoom::swipe(&[(0.0, -30.0), (0.0, -30.0)], std::time::Instant::now());
    ui.run_sent(take(short).view_with(fx), swipe);
    assert_ne!(
        y(&mut ui, short, "First effect"),
        still,
        "the strip's swipe"
    );
}

/// A wheel turned `lines` (down, below zero).
fn wheel(lines: f32) -> Event {
    Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Lines { x: 0.0, y: lines },
    })
}

#[test]
fn the_inspector_asks_again_for_the_metrics_it_shows_and_only_those() {
    // Asking for the dock's halves, or for the pair, computes what the
    // inspector does not show.
    let vm = Vm::new().track(vocal("t1"));
    assert_eq!(
        vm.inspector().analysis_heal(true),
        Some(Message::HealSelectedAnalysis {
            spectrogram: Some(false),
            metrics: Some(true),
        })
    );
    assert_eq!(vm.inspector().analysis_heal(false), None);
    // Closed, or nothing to analyze: nothing.
    let closed = Inspector {
        open: false,
        ..vm.inspector()
    };
    assert_eq!(closed.analysis_heal(true), None);
    assert_eq!(Vm::new().inspector().analysis_heal(true), None);
    let mut backing = vocal("b");
    backing.kind = AudioTrackKind::Accompaniment;
    assert_eq!(
        Vm::new().track(backing).inspector().analysis_heal(true),
        None
    );
}

/// Where the volume slider is: left of its dB readout's column.
fn volume_fader(ui: &mut LiveUi, vm: &Vm) -> Point {
    let readout = bounds(ui, vm, "0.0 dB");
    let box_left = readout.x + readout.width - FOOTER_DB_WIDTH;
    Point::new(box_left - 10.0 - 30.0, readout.center_y())
}

fn volumes(messages: &[Message]) -> Vec<(String, f64)> {
    messages
        .iter()
        .filter_map(|m| match m {
            Message::SetTrackVolumeLive { track_id, volume } => Some((track_id.clone(), *volume)),
            _ => None,
        })
        .collect()
}

#[test]
fn another_take_selected_under_a_held_fader_gets_its_own() {
    // An import landing selects its take. Unkeyed, the inspector handed the
    // new take the fader the user was still holding, and the rest of the
    // drag set its volume.
    let t1 = Vm::new().track(vocal("t1"));
    let t2 = Vm::new().track(vocal("t2"));
    let mut ui = ui();
    let at = volume_fader(&mut ui, &t1);
    ui.point_at(at);
    let pressed = ui.run(t1.view(), [press()]);
    assert_eq!(volumes(&pressed).len(), 1, "the press sets t1's level");
    let after = ui.run(t2.view(), [move_to(at.x - 20.0, at.y), release()]);
    assert!(volumes(&after).is_empty(), "{after:?}");

    // The same take, still held, keeps its drag.
    let mut ui = self::ui();
    ui.point_at(at);
    let _ = ui.run(t1.view(), [press()]);
    let after = ui.run(t1.view(), [move_to(at.x - 20.0, at.y), release()]);
    assert_eq!(volumes(&after).len(), 1);
    assert_eq!(after.last(), Some(&Message::CommitTrackVolume));
}

#[test]
fn the_footer_volume_holds_its_knob_and_a_double_click_resets_it_to_0_db() {
    use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick};
    // A click a little off the knob's centre moved the level, and a double
    // click did nothing; the mixer's faders did both right.
    let vm = Vm::new().track(vocal("t1"));
    let mut ui = ui();
    // At 0 dB (1.0) the 10 px knob sits at the slider's right end.
    let readout = bounds(&mut ui, &vm, "0.0 dB");
    let right = readout.x + readout.width - FOOTER_DB_WIDTH - 10.0;
    ui.point_at(Point::new(right - 7.0, readout.center_y()));
    // The clicks at successive ticks of the clock the slider times them
    // by: a double click however busy the machine.
    let mut click = || handled_at(tick(), || ui.run(vm.view(), [press(), release()]));
    assert!(click().is_empty());
    assert_eq!(
        click(),
        [
            Message::SetTrackVolumeLive {
                track_id: "t1".into(),
                volume: 1.0
            },
            Message::CommitTrackVolume
        ]
    );
}

#[test]
fn a_selected_take_renders_its_channel_strip() {
    let vm = Vm::new().track(vocal("t1")).buses(vec![bus("a", "Reverb")]);
    let mut ui = ui();
    assert_eq!(count(&mut ui, &vm, "Output"), 1);
    // Its header: the name, and what it is (the number left out: the name
    // already reads it).
    assert_eq!(count(&mut ui, &vm, "Take 1"), 1);
    assert_eq!(count(&mut ui, &vm, "Interpretation 1 · 0:05 · Jan 1"), 1);
    // The footer.
    assert_eq!(count(&mut ui, &vm, "0.0 dB"), 1);
}

#[test]
fn a_backing_strip_plays_dry_and_routes_nowhere() {
    // The Original as well, which it called the backing track.
    for kind in [AudioTrackKind::Accompaniment, AudioTrackKind::Reference] {
        let mut backing = vocal("b");
        backing.kind = kind;
        let vm = Vm::new().track(backing).buses(vec![bus("a", "Reverb")]);
        let mut ui = ui();
        assert_eq!(count(&mut ui, &vm, NO_EFFECTS), 1);
        assert_eq!(count(&mut ui, &vm, "Output"), 0);
        assert_eq!(count(&mut ui, &vm, "M"), 1);
    }
}

// ---------------------------------------------------------------- aux sends

fn send_levels(messages: &[Message]) -> Vec<f64> {
    messages
        .iter()
        .filter_map(|m| match m {
            Message::SetTrackSendLevelLive { level_db, .. } => Some(*level_db),
            _ => None,
        })
        .collect()
}

#[test]
fn a_send_pulled_all_the_way_down_is_off_not_at_minus_48_db() {
    // The bottom sent at -48 dB under a "-∞" label: still feeding the bus.
    let vm = Vm::new()
        .track(with_sends(vocal("t1"), &["a"]))
        .buses(vec![bus("a", "Reverb")]);
    let mut ui = ui();
    let target = bounds(&mut ui, &vm, "Reverb");
    // The level's slider is under the target's pop-up (a 22 px row, then a
    // 24 px one), from the 62 px label column and its 8 px gap.
    let left = 14.0 + 62.0 + 8.0;
    let y = target.center_y() + 11.0 + 12.0;
    ui.point_at(Point::new(left + 1.0, y));
    let messages = ui.run(vm.view(), [press(), move_to(left - 39.0, y), release()]);
    let levels = send_levels(&messages);
    assert!(!levels.is_empty(), "{messages:?}");
    assert_eq!(*levels.last().unwrap(), SEND_OFF_DB);
    assert_eq!(messages.last(), Some(&Message::CommitFx));
}

// A send's level had no double click back to 0 dB, where the volume
// slider beside it, the faders and the FX sliders all go back to theirs.
#[test]
fn a_double_click_puts_a_send_back_at_0_db() {
    use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick};
    let at = |level_db: f64| {
        let mut t = with_sends(vocal("t1"), &["a"]);
        t.sends[0].level_db = level_db;
        Vm::new().track(t).buses(vec![bus("a", "Reverb")])
    };
    let mut ui = ui();
    let target = bounds(&mut ui, &at(-32.0), "Reverb");
    // On the level's slider (see the test above), off its knob.
    let y = target.center_y() + 11.0 + 12.0;
    ui.point_at(Point::new(14.0 + 62.0 + 8.0 + 20.0, y));
    // The clicks at successive ticks of the clock the slider times them
    // by: a double click however busy the machine.
    let mut click = |vm: Vm| handled_at(tick(), || ui.run(vm.view(), [press(), release()]));
    let first = click(at(-32.0));
    let [set] = send_levels(&first)[..] else {
        panic!("a level where it was clicked: {first:?}");
    };
    assert_ne!(set, 0.0);
    // The second lands on the knob, where the first put it.
    let second = click(at(set));
    assert_eq!(send_levels(&second), [0.0], "{second:?}");
    assert_eq!(second.last(), Some(&Message::CommitFx));
}

// A send's level slider's tooltip read "Double-click to reset" with nothing
// above it to say what it would reset, where the volume's names it.
#[test]
fn a_sends_level_tip_names_it_above_its_reset() {
    use crate::ui::core::widgets::controls::with_reset_hint;
    use crate::ui::core::widgets::material_tooltip::testing::tip_reads;
    let vm = Vm::new()
        .track(with_sends(vocal("t1"), &["a"]))
        .buses(vec![bus("a", "Reverb")]);
    let target = bounds(&mut ui(), &vm, "Reverb");
    // On the level's slider (see the tests above).
    let at = Point::new(14.0 + 62.0 + 8.0 + 20.0, target.center_y() + 11.0 + 12.0);
    assert!(tip_reads(
        WINDOW,
        at,
        vm.view(),
        &with_reset_hint(SEND_LEVEL_TIP)
    ));
}

#[test]
fn the_add_menu_offers_only_buses_no_slot_already_feeds() {
    let mut vm = Vm::new().track(with_sends(vocal("t1"), &["a"])).buses(vec![
        bus("a", "Reverb"),
        bus("b", "Delay"),
        bus("c", "Room"),
    ]);
    let mut ui = ui();
    // Slot 0's chip already shows "Reverb", so count occurrences rather than
    // absence: if the menu offered it too there would be a second one.
    assert_eq!(count(&mut ui, &vm, "Reverb"), 1);
    let add = InspectorMenu::AddSend(Channel::Track("t1".into()));
    // The empty slot's pop-up adds a send.
    assert_eq!(
        tap(&mut ui, &vm, EMPTY_SLOT),
        vec![Message::OpenMenu(add.clone())]
    );
    vm.open_menu = Some(add);

    assert_eq!(
        count(&mut ui, &vm, "Reverb"),
        1,
        "still only the chip — bus a is already fed by slot 0"
    );
    assert_eq!(count(&mut ui, &vm, "Delay"), 1);
    assert_eq!(count(&mut ui, &vm, "Room"), 1);

    assert_eq!(
        tap(&mut ui, &vm, "Delay"),
        vec![Message::AddTrackSend {
            track_id: "t1".into(),
            bus_id: "b".into(),
        }]
    );
}

#[test]
fn the_retarget_menu_offers_this_slots_own_target_plus_the_unused_ones() {
    let mut vm = Vm::new()
        .track(with_sends(vocal("t1"), &["a", "b"]))
        .buses(vec![
            bus("a", "Reverb"),
            bus("b", "Delay"),
            bus("c", "Room"),
        ]);
    let mut ui = ui();
    // Slot 0's chip carries its current target's name; slot 1's carries
    // "Delay". Nothing else is on screen yet.
    assert_eq!(count(&mut ui, &vm, "Reverb"), 1);
    assert_eq!(count(&mut ui, &vm, "Delay"), 1);
    assert_eq!(count(&mut ui, &vm, "Room"), 0);

    let retarget = InspectorMenu::RetargetSend(Channel::Track("t1".into()), 0);
    assert_eq!(
        tap(&mut ui, &vm, "Reverb"),
        vec![Message::OpenMenu(retarget.clone())]
    );
    vm.open_menu = Some(retarget);

    assert_eq!(
        count(&mut ui, &vm, "Reverb"),
        2,
        "the chip plus its own target as an option"
    );
    assert_eq!(
        count(&mut ui, &vm, "Delay"),
        1,
        "still only slot 1's chip — a bus another slot feeds is never offered"
    );
    assert_eq!(count(&mut ui, &vm, "Room"), 1, "unused, so offered");

    assert_eq!(
        tap(&mut ui, &vm, "Room"),
        vec![Message::SetTrackSendTarget {
            track_id: "t1".into(),
            slot: 0,
            bus_id: "c".into(),
        }]
    );
}

// Two devices each made a "Bus 1" offline: every menu that lists buses by
// name says under each what tells it from the other, the same in each menu.
#[test]
fn the_bus_menus_tell_two_buses_of_one_name_apart() {
    let mut routed = vocal("t2");
    routed.bus_id = Some("b".into());
    let mut vm = Vm::new().track(with_sends(vocal("t1"), &["c"])).buses(vec![
        bus("a", "Bus 1"),
        bus("b", "Bus 1"),
        bus("c", "Room"),
    ]);
    vm.takes = vec![Arc::new(routed)];
    let t1 = || Channel::Track("t1".into());
    let (unfed, fed) = (UNFED_BUS, "1 take");
    for (menu, picks) in [
        (
            InspectorMenu::Output(t1()),
            Message::SetTrackBus {
                track_id: "t1".into(),
                bus_id: Some("b".into()),
            },
        ),
        (
            InspectorMenu::AddSend(t1()),
            Message::AddTrackSend {
                track_id: "t1".into(),
                bus_id: "b".into(),
            },
        ),
        (
            InspectorMenu::RetargetSend(t1(), 0),
            Message::SetTrackSendTarget {
                track_id: "t1".into(),
                slot: 0,
                bus_id: "b".into(),
            },
        ),
    ] {
        let mut ui = ui();
        vm.open_menu = Some(menu.clone());
        assert_eq!(count(&mut ui, &vm, unfed), 1, "{menu:?}");
        assert_eq!(tap(&mut ui, &vm, fed), vec![picks], "{menu:?}");
    }
    // Names of their own say nothing under them.
    vm.buses[1] = bus("b", "Bus 2");
    let mut ui = ui();
    for menu in [InspectorMenu::Output(t1()), InspectorMenu::AddSend(t1())] {
        vm.open_menu = Some(menu);
        for subtitle in [unfed, fed, MAIN_OUTPUT] {
            assert_eq!(count(&mut ui, &vm, subtitle), 0, "{subtitle}");
        }
    }
    // The master's is a name in the output's menu too.
    vm.buses[1] = bus("b", MASTER);
    vm.open_menu = Some(InspectorMenu::Output(t1()));
    assert_eq!(
        tap(&mut ui, &vm, MAIN_OUTPUT),
        vec![Message::SetTrackBus {
            track_id: "t1".into(),
            bus_id: None,
        }]
    );
    assert_eq!(count(&mut ui, &vm, fed), 1);
}

// Closed, a pop-up read "Bus 1" whichever of the two it was, and so did the
// title of either: a tooltip says which, as the menus do.
#[test]
fn a_name_two_buses_have_says_which_it_is_in_its_tooltip() {
    use crate::ui::core::widgets::material_tooltip::testing::{shows_tip, tip_reads};

    let mut t = with_sends(vocal("t1"), &["b"]);
    t.bus_id = Some("a".into());
    let buses = vec![bus("a", "Bus 1"), bus("b", "Bus 1"), bus("c", "Room")];
    let mut vm = Vm::new().track(t.clone()).buses(buses.clone());
    vm.takes = vec![Arc::new(t.clone())];
    let tip = |vm: &Vm, label: &str, n: usize, tip: &str| {
        let at = nth(&mut ui(), vm, label, n).center();
        tip_reads(WINDOW, at, vm.view(), tip)
    };
    // The send's target, then the output.
    assert!(tip(&vm, "Bus 1", 0, "Bus 1 \u{b7} 1 send"));
    assert!(tip(&vm, "Bus 1", 1, "Bus 1 \u{b7} 1 take"));
    // The master while a bus has its name.
    vm.track.as_mut().expect("the take").bus_id = None;
    vm.buses[0] = bus("a", MASTER);
    assert!(tip(&vm, MASTER, 0, "Master \u{b7} The main output"));
    // A bus's title; one with a name of its own, shown whole, has no tip.
    let takes = vec![Arc::new(t)];
    let mut selected = Vm::new().bus(Arc::clone(&buses[1])).buses(buses.clone());
    selected.takes = takes.clone();
    assert!(tip(&selected, "Bus 1", 0, "Bus 1 \u{b7} 1 send"));
    let mut selected = Vm::new().bus(Arc::clone(&buses[2])).buses(buses);
    selected.takes = takes;
    let title = nth(&mut ui(), &selected, "Room", 0).center();
    assert!(!shows_tip(WINDOW, title, || selected.view()));
}

#[test]
fn removing_a_send_passes_the_slot_index() {
    let vm = Vm::new()
        .track(with_sends(vocal("t1"), &["a", "b"]))
        .buses(vec![bus("a", "Reverb"), bus("b", "Delay")]);
    let mut ui = ui();
    // One remove affordance per slot, in slot order.
    assert_eq!(count(&mut ui, &vm, REMOVE_SEND), 2);
    assert_eq!(
        tap_nth(&mut ui, &vm, REMOVE_SEND, 1),
        vec![Message::RemoveTrackSend {
            track_id: "t1".into(),
            slot: 1,
        }]
    );
}

#[test]
fn the_add_affordance_disappears_at_the_send_cap() {
    let ids: Vec<String> = (0..MAX_SENDS).map(|i| format!("b{i}")).collect();
    let buses: Vec<Arc<FxBus>> = ids.iter().map(|b| bus(b, &format!("Bus {b}"))).collect();
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let vm = Vm::new()
        .track(with_sends(vocal("t1"), &refs))
        .buses(buses.clone());
    assert_eq!(count(&mut ui(), &vm, EMPTY_SLOT), 0);
    // A slot short of the cap, the empty slot offers the bus left.
    let vm = Vm::new()
        .track(with_sends(vocal("t1"), &refs[1..]))
        .buses(buses);
    assert_eq!(count(&mut ui(), &vm, EMPTY_SLOT), 1);
}

// ------------------------------------------------------ take vs bus dispatch

#[test]
fn mute_and_solo_on_a_take_reach_the_track_methods() {
    let vm = Vm::new().track(vocal("t1"));
    let mut ui = ui();
    assert_eq!(
        tap(&mut ui, &vm, "M"),
        vec![Message::ToggleMute("t1".into())]
    );
    assert_eq!(
        tap(&mut ui, &vm, "S"),
        vec![Message::ToggleSolo("t1".into())]
    );
}

#[test]
fn mute_and_solo_on_a_bus_reach_the_bus_methods() {
    let a = bus("a", "Reverb");
    let vm = Vm::new().bus(a.clone()).buses(vec![a]);
    let mut ui = ui();
    assert_eq!(
        tap(&mut ui, &vm, "M"),
        vec![Message::ToggleBusMute("a".into())]
    );
    assert_eq!(
        tap(&mut ui, &vm, "S"),
        vec![Message::ToggleBusSolo("a".into())]
    );
}

#[test]
fn a_buss_pan_and_fader_commit_its_fx_and_a_takes_its_volume() {
    let a = bus("a", "Reverb");
    let vm = Vm::new().bus(a.clone()).buses(vec![a]);
    let mut ui = ui();
    let at = volume_fader(&mut ui, &vm);
    ui.point_at(at);
    let messages = ui.run(vm.view(), [press(), move_to(at.x + 5.0, at.y), release()]);
    assert!(matches!(
        messages.first(),
        Some(Message::SetBusVolumeLive { bus_id, .. }) if bus_id == "a"
    ));
    assert_eq!(messages.last(), Some(&Message::CommitFx));
}

// ----------------------------------------------------------- menu placement

// The send chips and the bus OUTPUT chip opened their menus from an
// ANCESTOR's context, so the menu dropped below the whole sends section /
// footer (or at its left edge) instead of under the chip that was clicked.
#[test]
fn the_add_send_menu_opens_under_its_chip() {
    let mut vm = Vm::new()
        .track(with_sends(vocal("t1"), &["a", "b"]))
        .buses(vec![
            bus("a", "Reverb"),
            bus("b", "Delay"),
            bus("c", "Room"),
        ]);
    let mut ui = ui();
    let chip = bounds(&mut ui, &vm, EMPTY_SLOT);
    vm.open_menu = Some(InspectorMenu::AddSend(Channel::Track("t1".into())));
    let item = bounds(&mut ui, &vm, "Room");
    assert!(item.y - (chip.y + chip.height) < 30.0, "{chip:?} {item:?}");
    assert!(item.y > chip.y + chip.height);
}

#[test]
fn a_buss_output_menu_opens_under_its_chip() {
    // A panel shorter than the window, so the menu has room below it.
    let mut vm = Vm::new()
        .bus(bus("a", "Reverb"))
        .buses(vec![bus("a", "Reverb"), bus("b", "Delay")])
        .height(900.0);
    let mut ui = ui();
    let chip = bounds(&mut ui, &vm, MASTER);
    vm.open_menu = Some(InspectorMenu::Output(Channel::Bus("a".into())));
    // The menu's first row repeats the chip's label.
    let item = nth(&mut ui, &vm, MASTER, 1);
    assert!((item.x - chip.x).abs() < 30.0, "{chip:?} {item:?}");
    assert!(item.y - (chip.y + chip.height) < 30.0);
    assert!(item.y > chip.y + chip.height);
}

#[test]
fn a_menu_for_another_channel_is_not_shown_over_this_one() {
    let mut vm = Vm::new().track(vocal("t1")).buses(vec![bus("a", "Reverb")]);
    vm.open_menu = Some(InspectorMenu::Output(Channel::Track("t0".into())));
    assert_eq!(count(&mut ui(), &vm, MASTER), 1, "only the chip");
}

#[test]
fn a_tap_outside_the_open_menu_dismisses_it() {
    let mut vm = Vm::new().track(vocal("t1")).buses(vec![bus("a", "Reverb")]);
    vm.open_menu = Some(InspectorMenu::Output(Channel::Track("t1".into())));
    let mut ui = ui();
    ui.point_at(Point::new(800.0, 300.0));
    let messages = ui.run(vm.view(), iced_test::simulator::click());
    assert_eq!(messages, vec![Message::DismissMenu]);
    assert!(messages[0].closes_menu());
    assert!(!Message::OpenMenu(InspectorMenu::AddSend(Channel::Bus("a".into()))).closes_menu());
}

// ----------------------------------------------------------- output routing

#[test]
fn a_take_can_be_routed_to_a_bus_and_back_to_the_master() {
    let mut vm = Vm::new().track(vocal("t1")).buses(vec![bus("a", "Reverb")]);
    let mut ui = ui();
    let output = InspectorMenu::Output(Channel::Track("t1".into()));
    assert_eq!(
        tap(&mut ui, &vm, MASTER),
        vec![Message::OpenMenu(output.clone())]
    );
    vm.open_menu = Some(output);
    assert_eq!(
        tap(&mut ui, &vm, "Reverb"),
        vec![Message::SetTrackBus {
            track_id: "t1".into(),
            bus_id: Some("a".into()),
        }]
    );
    assert_eq!(
        tap_nth(&mut ui, &vm, MASTER, 1),
        vec![Message::SetTrackBus {
            track_id: "t1".into(),
            bus_id: None,
        }]
    );
}

// A bus name has no length cap, and the chip sat after a Spacer with no
// bound: a long name ran the chip past the inspector's edge.
const LONG: &str = "A return bus with a name well past the chip";

fn expect_inside_panel(vm: &Vm) {
    let name = bounds(&mut ui(), vm, LONG);
    assert!(name.x + name.width <= CONTENT_W - 14.0 + 0.5, "{name:?}");
}

#[test]
fn a_long_bus_name_stays_inside_a_takes_output_row() {
    let mut t = vocal("t1");
    t.bus_id = Some("a".into());
    expect_inside_panel(&Vm::new().track(t).buses(vec![bus("a", LONG)]));
}

#[test]
fn a_long_bus_name_stays_inside_a_buss_output_row() {
    let routed = Arc::new(FxBus {
        output_bus_id: Some("a".into()),
        ..FxBus::new("b", "Delay", TrackFx::flat())
    });
    expect_inside_panel(
        &Vm::new()
            .bus(routed.clone())
            .buses(vec![bus("a", LONG), routed]),
    );
}

/// Bounding the chip with a Flexible beside the row's Spacer split the free
/// space in half: the chip came off the right edge, and ordinary names
/// ellipsized with most of the row empty. The pop-up fills its column: its
/// name starts 8 px in and shows whole, clear of the chevron.
fn expect_whole_in_its_popup(vm: &Vm, name: &str) {
    let mut ui = ui();
    let shown = bounds(&mut ui, vm, name);
    let natural = iced_test::Simulator::<(), Theme, Renderer>::with_size(
        Settings::default(),
        WINDOW,
        text(name.to_string()).size(11),
    )
    .find(name)
    .expect("the name")
    .bounds();
    assert!(
        (shown.width - natural.width).abs() < 0.5,
        "\"{name}\" shows whole: {shown:?} vs {natural:?}"
    );
    let popup_left = 14.0 + PARAMETER_LABEL_WIDTH + 8.0;
    let popup_right = CONTENT_W - 14.0 - PARAMETER_VALUE_WIDTH - 8.0;
    assert!((shown.x - (popup_left + 8.0)).abs() < 0.5, "{shown:?}");
    // The chevron: 10 px, 6 px in from the right, 8 px after the name.
    assert!(shown.x + shown.width <= popup_right - 6.0 - 10.0 - 8.0 + 0.5);
}

#[test]
fn a_takes_output_popup_shows_its_name_whole() {
    let mut t = vocal("t1");
    t.bus_id = Some("a".into());
    expect_whole_in_its_popup(
        &Vm::new().track(t).buses(vec![bus("a", "Vocal plate")]),
        "Vocal plate",
    );
}

#[test]
fn a_buss_output_popup_shows_its_name_whole() {
    let routed = Arc::new(FxBus {
        output_bus_id: Some("a".into()),
        ..FxBus::new("b", "Delay", TrackFx::flat())
    });
    expect_whole_in_its_popup(
        &Vm::new()
            .bus(routed.clone())
            .buses(vec![bus("a", "Vocal plate"), routed]),
        "Vocal plate",
    );
}

#[test]
fn a_buss_own_output_never_offers_itself() {
    let mut vm = Vm::new()
        .bus(bus("a", "Reverb"))
        .buses(vec![bus("a", "Reverb"), bus("b", "Delay")]);
    vm.open_menu = Some(InspectorMenu::Output(Channel::Bus("a".into())));
    let mut ui = ui();
    // Only the other bus is a legal destination; routing a bus into itself
    // is a feedback loop the menu must not even offer.
    assert_eq!(count(&mut ui, &vm, "Delay"), 1);
    assert_eq!(
        count(&mut ui, &vm, "Reverb"),
        1,
        "the bus's own header only — never itself as a destination"
    );
    assert_eq!(
        tap(&mut ui, &vm, "Delay"),
        vec![Message::SetBusOutput {
            bus_id: "a".into(),
            output_bus_id: Some("b".into()),
        }]
    );
}

// Bus 2's Output on Bus 1: Bus 1's Output and Send menus offered Bus 2,
// and choosing it showed "Can't route there — it would create a feedback
// loop."
#[test]
fn a_buss_routing_menus_leave_out_the_buses_that_would_loop_back_to_it() {
    let a = bus("a", "Reverb");
    let b = Arc::new(FxBus {
        output_bus_id: Some("a".into()),
        ..(*bus("b", "Delay")).clone()
    });
    let c = bus("c", "Room");
    let buses = vec![a.clone(), b, c];
    for menu in [
        InspectorMenu::Output(Channel::Bus("a".into())),
        InspectorMenu::AddSend(Channel::Bus("a".into())),
    ] {
        let mut vm = Vm::new().bus(a.clone()).buses(buses.clone());
        vm.open_menu = Some(menu.clone());
        let mut ui = ui();
        assert_eq!(count(&mut ui, &vm, "Room"), 1, "{menu:?}");
        assert_eq!(count(&mut ui, &vm, "Delay"), 0, "{menu:?}");
    }
}

// Regression guard: the inspector built its FxPanel without a key, so
// selecting another take (or bus) reused the panel's element tree and the
// EQ's live state — the analyzer's smoothed spectrum, adaptive ceiling and
// latched "has signal" flag — carried over from the previous channel. The
// FX panel's stand-in here is a fader: its held drag is widget state.

#[derive(Debug, Clone, PartialEq)]
enum Fx {
    Level(f64),
    End,
}

/// The panel with an "FX" caption over a 200 px fader standing in for the
/// FX panel; its messages come out as `ShowDockTab(Mixer)` so the panel's
/// message type stays the inspector's.
fn fx_view(vm: &Vm) -> Element<'_, Message> {
    vm.view_with(|_| {
        iced::widget::column![
            text("FX"),
            container(
                Element::from(studio_fader(0.5, Fx::Level, Fx::End))
                    .map(|_| Message::ShowDockTab(DockTab::Mixer))
            )
            .width(200),
        ]
        .height(Length::Fill)
        .into()
    })
}

fn fresh_fx_state(before: &Vm, after: &Vm) {
    let mut ui = ui();
    let caption = texts(&mut ui, fx_view(before))
        .into_iter()
        .find(|(c, _, _)| c == "FX")
        .expect("the FX slot is filled")
        .1;
    // Off the knob (at 100), so the press itself sets a level.
    let at = Point::new(caption.x + 60.0, caption.y + caption.height + 8.0);
    ui.point_at(at);
    let pressed = ui.run(fx_view(before), [press()]);
    assert_eq!(pressed.len(), 1, "the press reaches the FX panel");
    let moved = ui.run(fx_view(after), [move_to(at.x + 30.0, at.y), release()]);
    assert!(moved.is_empty(), "{moved:?}");

    // The same channel keeps its panel's state.
    let mut ui = self::ui();
    ui.point_at(at);
    let _ = ui.run(fx_view(before), [press()]);
    let moved = ui.run(fx_view(before), [move_to(at.x + 30.0, at.y), release()]);
    assert_eq!(moved.len(), 2, "{moved:?}");
}

#[test]
fn selecting_another_take_gives_the_fx_panel_fresh_state() {
    fresh_fx_state(&Vm::new().track(vocal("t1")), &Vm::new().track(vocal("t2")));
}

#[test]
fn selecting_another_bus_gives_the_fx_panel_fresh_state() {
    let (a, b) = (bus("a", "Reverb"), bus("b", "Delay"));
    fresh_fx_state(
        &Vm::new().bus(a.clone()).buses(vec![a.clone(), b.clone()]),
        &Vm::new().bus(b.clone()).buses(vec![a, b]),
    );
}

// --------------------------------------------------------------- the rail

#[test]
fn the_rail_and_the_header_toggle_the_inspector() {
    let vm = Vm::new().track(vocal("t1"));
    let closed = Inspector {
        open: false,
        ..vm.inspector()
    };
    let mut sim = iced_test::simulator(left_panel(closed, |_| Space::new().into(), id));
    sim.point_at(Point::new(17.0, 300.0));
    let _ = sim.simulate(iced_test::simulator::click());
    assert_eq!(
        sim.into_messages().collect::<Vec<_>>(),
        vec![Message::ToggleInspectorPanel]
    );
    let mut ui = ui();
    assert_eq!(count(&mut ui, &vm, "Inspector"), 1);
    assert_eq!(
        tap(&mut ui, &vm, "Hide inspector"),
        vec![Message::ToggleInspectorPanel]
    );
}

// ----------------------------------------------------------- the summary

const SR: i64 = 48000;
const HOP: i64 = 512;

/// Hand-built metrics: `f0` per frame (NaN unvoiced).
fn metrics_with(frames: usize, f0: impl Fn(usize) -> f64) -> Arc<VoiceMetrics> {
    let f0: Vec<f32> = (0..frames).map(|i| f0(i) as f32).collect();
    let nan = vec![f32::NAN; frames];
    Arc::new(VoiceMetrics {
        frames,
        hop: HOP,
        fft_size: 2048,
        sample_rate: SR,
        ring: vec![0.0; frames],
        tilt: vec![0.0; frames],
        cpp: vec![0.0; frames],
        loudness: vec![-20.0; frames],
        steady: None,
        active: f0.iter().map(|hz| u8::from(hz.is_finite())).collect(),
        f0,
        f1: nan.clone(),
        f2: nan.clone(),
        f3: nan.clone(),
        h1h2: nan,
        h1h2_avg: f64::NAN,
        ring_avg: 0.0,
        tilt_avg: 0.0,
        cpp_avg: 12.345,
        peak_dbfs: f64::NAN,
        clipped_fraction: 0.0,
        snr_db: f64::NAN,
    })
}

/// A sung note at `hz`, `cents` off and wobbling `wobble` cents at 5.5 Hz.
fn sung(hz: f64, cents: f64, wobble: f64, frames: usize) -> Arc<VoiceMetrics> {
    let fps = SR as f64 / HOP as f64;
    metrics_with(frames, |i| {
        if i < 5 || i + 5 >= frames {
            return f64::NAN;
        }
        let c = cents + wobble * (2.0 * PI * 5.5 * i as f64 / fps).sin();
        hz * pow_f64(2.0, c / 1200.0)
    })
}

fn profile() -> VoiceProfile {
    VoiceProfile {
        low_midi: Some(57),
        high_midi: Some(76),
        tess_lo_midi: Some(60),
        tess_hi_midi: Some(70),
        passaggio_midi: Some(64),
        passaggio_jump_db: 3.0,
        soft_db: -32.0,
        loud_db: -11.6,
        median_db: -20.0,
    }
}

fn register() -> RegisterMap {
    RegisterMap {
        score: Vec::new(),
        chest_pct: 40.4,
        mix_pct: 35.0,
        head_pct: 24.6,
        voiced_frames: 100,
    }
}

fn ltas(singers_formant_db: f64, alpha_ratio: f64) -> Ltas {
    Ltas {
        db: vec![-40.0; 8],
        bin_hz: 100.0,
        max_hz: 800.0,
        max_db: -10.0,
        alpha_ratio,
        singers_formant_db,
        frame_count: 10,
    }
}

fn summary<'a>(track: &'a AudioTrack) -> VoiceSummary<'a> {
    VoiceSummary {
        selected_track: Some(track),
        spectrogram_loading: false,
        metrics_loading: false,
        no_analysis: None,
        metrics: None,
        profile: None,
        register: None,
        ltas: None,
    }
}

fn summary_texts(s: VoiceSummary<'_>) -> Vec<String> {
    let mut ui = iced_test::Simulator::with_size(
        Settings::default(),
        Size::new(PANEL_WIDTH * 2.0, 600.0),
        voice_summary_view(s),
    );
    let mut found = Vec::new();
    let _ = ui.find(|candidate: Candidate<'_>| {
        if let Candidate::Text { content, .. } = candidate {
            found.push(content.to_string());
        }
        None::<()>
    });
    found
}

#[test]
fn the_summary_says_why_it_shows_nothing() {
    let take = vocal("t1");
    let none = VoiceSummary {
        selected_track: None,
        ..summary(&take)
    };
    // As every tab says it. "Select a recorded take to analyze." told the
    // singer of a new song to select what is not there.
    assert_eq!(
        voiceprint_view::SELECT_TAKE_HINT,
        "Record or select a take to analyze it."
    );
    assert_eq!(summary_texts(none), [voiceprint_view::SELECT_TAKE_HINT]);
    let mut backing = vocal("b");
    backing.kind = AudioTrackKind::Reference;
    assert!(summary_texts(summary(&backing)).contains(&voiceprint_view::BACKING_HINT.to_string()));
    let loading = VoiceSummary {
        metrics_loading: true,
        ..summary(&take)
    };
    assert!(summary_texts(loading).contains(&"Analyzing…".to_string()));
    // As every tab says it, in the middle as theirs is (it said "No
    // analysis for this take." at the top), and with no Live hint: the
    // summary does not show the mic.
    assert!(summary_texts(summary(&take))
        .contains(&"Analysis is available for recorded takes (WAV).".to_string()));
    let empty = AudioTrack::new(
        "t2",
        AudioTrackKind::Vocal,
        "Take 2",
        DateTime::utc_ymd(2026, 1, 1),
    );
    assert!(summary_texts(summary(&empty)).contains(&"No audio in this take yet.".to_string()));
}

/// A silent take's summary was "No pitch detected" and six dashes. One with
/// no pitch but a loudness (a breath) still has cards.
#[test]
fn the_summary_of_a_silent_take_says_that_it_is_silent() {
    let take = vocal("t1");
    let texts_of = |samples: &[f32]| {
        let got = compute_voice_metrics_and_spectrogram(samples, SR, AnalysisParams::default());
        let m = Arc::new(got.metrics);
        let p = analyze_voice_profile(&m, VoiceProfileOptions::default());
        summary_texts(VoiceSummary {
            metrics: Some(&m),
            profile: Some(&p),
            ..summary(&take)
        })
    };
    let silent = texts_of(&vec![0.0; SR as usize * 3]);
    assert_eq!(silent, [super::super::analysis_lanes::SILENT_HINT]);
    // White noise from a fixed seed.
    let mut seed = 1u32;
    let breath: Vec<f32> = (0..SR * 3)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            0.05 * (f64::from(seed) / f64::from(u32::MAX) * 2.0 - 1.0) as f32
        })
        .collect();
    let breath = texts_of(&breath);
    for card in ["No pitch detected", "Dynamics"] {
        assert!(breath.iter().any(|t| t == card), "{card} in {breath:?}");
    }
}

/// The Range and the Register card stand side by side, the first 2 px the
/// taller.
#[test]
fn the_two_cards_at_the_top_of_the_summary_are_as_tall() {
    let take = vocal("t1");
    let (m, p) = (sung(220.0, 0.0, 0.0, 120), profile());
    let (l, reg) = (ltas(8.4, -12.5), register());
    let s = VoiceSummary {
        metrics: Some(&m),
        profile: Some(&p),
        register: Some(&reg),
        ltas: Some(&l),
        ..summary(&take)
    };
    let size = Size::new(PANEL_WIDTH * 4.0, 600.0);
    let mut ui = iced_test::Simulator::with_size(Settings::default(), size, voice_summary_view(s));
    let mut boxes = Vec::new();
    let _ = ui.find(|candidate: Candidate<'_>| {
        if let Candidate::Container { bounds, .. } = candidate {
            boxes.push(bounds);
        }
        None::<()>
    });
    // The card of a label is the box it stands 10 px down and 12 px into.
    let mut card = |label: &str| {
        let at = ui.find(label).expect("the label").bounds();
        let of = |b: &&iced::Rectangle| {
            (at.x - b.x - 12.0).abs() < 0.5 && (at.y - b.y - 10.0).abs() < 0.5
        };
        *boxes.iter().find(of).expect("its card")
    };
    let (range, register) = (card("Range"), card("Register"));
    assert_eq!((range.y, range.height), (register.y, register.height));
}

/// The six cards of what the real analysis makes of `samples`, what each
/// reads and where on its bar.
fn cards_of(samples: &[f32]) -> Vec<(String, Option<f32>)> {
    let params = AnalysisParams::default();
    let got = compute_voice_metrics_and_spectrogram(samples, SR, params);
    let m = Arc::new(got.metrics);
    let profile = analyze_voice_profile(&m, VoiceProfileOptions::default());
    let ltas = compute_ltas(&got.spectrogram, Some(&m));
    let cells = summary_cells(&m, &profile, Some(&ltas));
    cells.into_iter().map(|c| (c.value, c.level)).collect()
}

/// Of a take of nothing (macOS with the microphone not allowed) the singer's
/// formant and the brightness read 0 dB, with full bars, and its vibrato
/// "straight".
#[test]
fn a_silent_takes_cards_read_nothing() {
    let nothing = ("—".to_string(), None);
    assert_eq!(cards_of(&vec![0.0; SR as usize * 3]), vec![nothing; 6]);
    // Not so one sung as quietly as can be heard, at -60 dBFS.
    let quiet: Vec<f32> = (0..SR * 3)
        .map(|i| 0.001 * (2.0 * PI * 220.0 * i as f64 / SR as f64).sin() as f32)
        .collect();
    let cards = cards_of(&quiet);
    assert_eq!(cards[1].0, "straight");
    assert!(cards[3].1.is_some() && cards[5].1.is_some(), "{cards:?}");
}

#[test]
fn an_in_tune_straight_take_reads_as_such() {
    let take = vocal("t1");
    let m = sung(220.0, 0.0, 0.0, 120);
    let p = profile();
    let l = ltas(8.4, -12.5);
    let reg = register();
    let cells = summary_cells(&m, &p, Some(&l));
    let shown: Vec<(&str, &str, &str)> = cells
        .iter()
        .map(|c| (c.label, c.value.as_str(), c.sub.as_str()))
        .collect();
    assert_eq!(
        shown,
        vec![
            ("In tune", "100%", "of notes"),
            ("Vibrato", "straight", "no vibrato"),
            ("Clarity", "12.3 dB", "avg CPP"),
            // Not "Ring": the Timbre tab's Ring is another measure.
            ("Singer\u{2019}s formant", "8 dB", "avg spectrum"),
            ("Dynamics", "20 dB", "soft → loud"),
            // A true minus, as the Timbre tab's readings have.
            ("Brightness", "\u{2212}13 dB", "α ratio"),
        ]
    );
    assert_eq!(cells[0].dot, Some(GOOD));
    assert_eq!(cells[1].dot, None);
    // The Singer's formant says what it weighs, and that the Timbre tab's
    // Ring weighs the same ring another way.
    let tips: Vec<Option<&str>> = cells.iter().map(|c| c.tip).collect();
    assert_eq!(
        tips,
        vec![
            None,
            None,
            None,
            Some(voiceprint_view::SINGERS_FORMANT_TIP),
            None,
            None
        ]
    );
    let tabs: Vec<DockTab> = cells.iter().map(|c| c.tab).collect();
    assert_eq!(
        tabs,
        vec![
            DockTab::Pitch,
            DockTab::Vibrato,
            DockTab::Timbre,
            DockTab::Ltas,
            DockTab::Dynamics,
            DockTab::Ltas,
        ]
    );

    let s = VoiceSummary {
        metrics: Some(&m),
        profile: Some(&p),
        register: Some(&reg),
        ltas: Some(&l),
        ..summary(&take)
    };
    let shown = summary_texts(s);
    for t in [
        "Voice summary",
        "A3 – E5",
        "19 st",
        "Range",
        "90% of singing",
        "In tune",
        "100%",
        "Register",
        "chest 40 · mix 35 · head 25",
    ] {
        assert!(shown.contains(&t.to_string()), "{t} in {shown:?}");
    }
}

// The summary's Singer's formant and Brightness (−30 to 0 dB, so nearly
// always negative) read "-14 dB" with a hyphen, shown and labelled, beside
// the Timbre tab's "−10.0 dB"; a Clarity just under zero read "−0.0 dB".
#[test]
fn the_summary_reads_its_levels_with_a_true_minus() {
    let take = vocal("t1");
    let mut m = (*sung(220.0, 0.0, 0.0, 120)).clone();
    m.cpp_avg = -0.04;
    let m = Arc::new(m);
    let p = profile();
    let l = ltas(-14.2, -6.0);
    let reg = register();
    let s = VoiceSummary {
        metrics: Some(&m),
        profile: Some(&p),
        register: Some(&reg),
        ltas: Some(&l),
        ..summary(&take)
    };
    let shown = summary_texts(s);
    for t in [
        "\u{2212}14 dB",
        "\u{2212}14",
        "\u{2212}6 dB",
        "\u{2212}6",
        "0.0 dB",
        "0.0",
    ] {
        assert!(shown.contains(&t.to_string()), "{t} in {shown:?}");
    }
    assert!(
        !shown
            .iter()
            .any(|t| t.starts_with(['-', '\u{2212}']) && t.contains("0.0")),
        "{shown:?}"
    );
    assert!(!shown.iter().any(|t| t.starts_with('-')), "{shown:?}");
}

// Only NaN read "—": an infinite average clarity read "-Infinity dB".
#[test]
fn an_infinite_clarity_reads_as_none() {
    let mut m = (*sung(220.0, 0.0, 0.0, 120)).clone();
    m.cpp_avg = f64::NEG_INFINITY;
    let cells = summary_cells(&Arc::new(m), &profile(), Some(&ltas(8.4, -12.5)));
    let clarity = cells
        .iter()
        .find(|c| c.label == "Clarity")
        .expect("Clarity");
    assert_eq!(clarity.value, "\u{2014}");
}

// The Summary's Singer's formant card read beside the Timbre tab's Ring
// with nothing to tell the two apart. Its tip says what it weighs.
#[test]
fn the_singers_formant_card_reads_what_it_weighs_in_a_tooltip() {
    use crate::ui::core::widgets::material_tooltip::testing::tip_fades_in;
    let take = vocal("t1");
    let m = sung(220.0, 0.0, 0.0, 120);
    let p = profile();
    let l = ltas(8.4, -12.5);
    let reg = register();
    let s = VoiceSummary {
        metrics: Some(&m),
        profile: Some(&p),
        register: Some(&reg),
        ltas: Some(&l),
        ..summary(&take)
    };
    let size = Size::new(PANEL_WIDTH * 2.0, 600.0);
    let mut ui = iced_test::Simulator::with_size(Settings::default(), size, voice_summary_view(s));
    let card = |ui: &mut iced_test::Simulator<'_, Message>, label: &str| {
        ui.find(label).expect("the card").bounds().center()
    };
    let formant = card(&mut ui, "Singer\u{2019}s formant");
    let clarity = card(&mut ui, "Clarity");
    let view = || {
        voice_summary_view(VoiceSummary {
            metrics: Some(&m),
            profile: Some(&p),
            register: Some(&reg),
            ltas: Some(&l),
            ..summary(&take)
        })
    };
    assert!(tip_fades_in(size, formant, view));
    assert!(!tip_fades_in(size, clarity, view));
}

#[test]
fn a_sharp_take_is_flagged() {
    let m = sung(220.0, 35.0, 0.0, 120);
    let cells = summary_cells(&m, &profile(), None);
    assert_eq!(cells[0].value, "0%");
    assert_eq!(cells[0].dot, Some(FLAG));
    assert_eq!(cells[1].value, "straight");
}

#[test]
fn the_vibrato_is_read_off_the_longest_note() {
    let m = sung(220.0, 0.0, 40.0, 400);
    let cells = summary_cells(&m, &profile(), None);
    let v = longest_note_vibrato(&m).expect("a note");
    assert!(v.present, "{v:?}");
    assert_eq!(
        cells[1].value,
        format!("{} Hz", to_string_as_fixed(v.rate_hz, 1))
    );
    assert_eq!(cells[1].sub, format!("±{}¢", round_to_i64(v.extent_cents)));
    let expected = if voiceprint_view::is_usual_vibrato_rate(v.rate_hz) {
        GOOD
    } else {
        WARN
    };
    assert_eq!(cells[1].dot, Some(expected));
    // No LTAS: the ring and brightness have no reading.
    assert_eq!(cells[3].value, "—");
    assert_eq!(cells[5].value, "—");
}

// "5.0 Hz" stood beside a yellow dot for one take and a green one for the
// next, and "85%" too.
#[test]
fn what_reads_the_same_has_the_same_dot() {
    let mut rates = std::collections::BTreeMap::new();
    for hz in (480..=520).map(|hundredths| f64::from(hundredths) / 100.0) {
        let m = metrics_with(400, |i| {
            let at = i as f64 * HOP as f64 / SR as f64;
            220.0 * 2f64.powf(0.5 / 12.0 * (2.0 * PI * hz * at).sin())
        });
        let [_, vibrato, ..] = summary_cells(&m, &profile(), None);
        let of_it = rates.entry(vibrato.value).or_insert(vibrato.dot);
        assert_eq!(*of_it, vibrato.dot, "{hz}");
    }
    assert_eq!(rates.get("5.0 Hz"), Some(&Some(GOOD)), "{rates:?}");
    assert_eq!(rates.get("4.9 Hz"), Some(&Some(WARN)), "{rates:?}");

    // A note in tune, and one that isn't.
    let mut shares = std::collections::BTreeMap::new();
    let mut close_to_85 = false;
    for good in 840..=860 {
        let m = metrics_with(1000, |i| match i {
            i if i < good => 220.0,
            _ => 220.0 * 2f64.powf(4.4 / 12.0),
        });
        let share = pitch_in_tune_percent(&pitch_notes_of(&m));
        close_to_85 |= (84.5..85.0).contains(&share);
        let [in_tune, ..] = summary_cells(&m, &profile(), None);
        let of_it = shares.entry(in_tune.value).or_insert(in_tune.dot);
        assert_eq!(*of_it, in_tune.dot, "{share}");
    }
    assert!(close_to_85, "one that reads more than it is");
    assert_eq!(shares.get("85%"), Some(&Some(GOOD)), "{shares:?}");
    assert_eq!(shares.get("84%"), Some(&Some(WARN)), "{shares:?}");
}

#[test]
fn a_take_with_no_notes_or_dynamics_reads_dashes() {
    let m = metrics_with(40, |_| f64::NAN);
    let p = VoiceProfile {
        low_midi: None,
        high_midi: None,
        soft_db: f64::NAN,
        ..profile()
    };
    let mut nan_ltas = ltas(f64::NAN, f64::INFINITY);
    let cells = summary_cells(&m, &p, Some(&nan_ltas));
    assert_eq!(cells[0].value, "—");
    assert_eq!(cells[0].dot, None);
    assert_eq!(cells[1].value, "—");
    assert_eq!(cells[3].value, "—", "a non-finite reading is no reading");
    assert_eq!(cells[4].value, "—");
    assert_eq!(cells[5].value, "—");
    nan_ltas.frame_count = 0;
    assert_eq!(summary_cells(&m, &p, Some(&nan_ltas))[3].value, "—");
    assert_eq!(range_line(&p), None);
}

#[test]
fn a_tap_on_a_cell_opens_its_dock_tab() {
    let take = vocal("t1");
    let m = sung(220.0, 0.0, 0.0, 120);
    let p = profile();
    let reg = register();
    let s = VoiceSummary {
        metrics: Some(&m),
        profile: Some(&p),
        register: Some(&reg),
        ..summary(&take)
    };
    for (label, tab) in [
        ("In tune", DockTab::Pitch),
        ("Clarity", DockTab::Timbre),
        ("Range", DockTab::Range),
        ("Register", DockTab::Registers),
        ("Dynamics", DockTab::Dynamics),
    ] {
        let mut ui = iced_test::simulator(voice_summary_view(s));
        ui.click(label).expect("on the summary");
        assert_eq!(
            ui.into_messages().collect::<Vec<_>>(),
            vec![Message::ShowDockTab(tab)],
            "{label}"
        );
    }
}

#[test]
fn a_clipped_or_noisy_take_is_flagged_above_the_summary() {
    let mut m = (*sung(220.0, 0.0, 0.0, 60)).clone();
    m.clipped_fraction = 0.0123;
    m.snr_db = 4.0;
    assert_eq!(
        quality_warning(&m).as_deref(),
        Some("Clipped 1.2% — lower the mic gain and re-record.")
    );
    m.clipped_fraction = 0.0;
    assert_eq!(
        quality_warning(&m).as_deref(),
        Some("Low SNR (4 dB) — record closer to the mic or in a quieter room.")
    );
    // Noise louder than the voice: a true minus, the words' hyphens kept.
    m.snr_db = -3.2;
    assert_eq!(
        quality_warning(&m).as_deref(),
        Some("Low SNR (\u{2212}3 dB) — record closer to the mic or in a quieter room.")
    );
    m.snr_db = 30.0;
    assert_eq!(quality_warning(&m), None);

    let take = vocal("t1");
    m.snr_db = 4.0;
    let m = Arc::new(m);
    let p = profile();
    let s = VoiceSummary {
        metrics: Some(&m),
        profile: Some(&p),
        ..summary(&take)
    };
    assert!(summary_texts(s)
        .contains(&"Low SNR (4 dB) — record closer to the mic or in a quieter room.".to_string()));
}

// ----------------------------------------------------------------- the pure

// The subtitle numbered a take by its place: reordered, "Take 2" read
// "Take 3 · Interpretation 1" under its name.
#[test]
fn a_takes_subtitle_is_its_interpretation_length_and_date_with_no_number() {
    let mut original = vocal("r");
    original.kind = AudioTrackKind::Reference;
    assert_eq!(
        take_subtitle(&original, Some("Tender"), false, false),
        "Original · 0:05 · Jan 1"
    );
    original.kind = AudioTrackKind::Accompaniment;
    assert!(take_subtitle(&original, None, false, false).starts_with("Backing track · "));
    let mut take = vocal("t1");
    take.display_name = "Take 2".into();
    assert_eq!(
        take_subtitle(&take, Some("Tender"), false, false),
        "Tender · 0:05 · Jan 1"
    );
    // After a name read from the right, the line went on from the right.
    assert_eq!(
        take_subtitle(&take, Some("שיר 2"), false, false),
        "\u{2068}שיר 2\u{2069} · 0:05 · Jan 1"
    );
    assert_eq!(take_subtitle(&take, None, false, false), "0:05 · Jan 1");
    // As the ruler and the song's card read a length: this was "150:00".
    let mut long = take.clone();
    long.clips[0].duration_ms = 9_000_000;
    assert_eq!(take_subtitle(&long, None, false, false), "2:30:00 · Jan 1");
    take.display_name = "Chorus only".into();
    assert_eq!(
        take_subtitle(&take, Some("Tender"), false, false),
        "Tender · 0:05 · Jan 1"
    );
    // One whose file is missing gave the length alone, beside its clip.
    assert_eq!(
        take_subtitle(&take, Some("Tender"), true, false),
        "Tender · Audio file missing · Jan 1"
    );
    // An empty take read "0:00".
    take.clips.clear();
    assert_eq!(
        take_subtitle(&take, Some("Tender"), false, false),
        "Tender · No audio · Jan 1"
    );
    // And so did one being sung into.
    assert_eq!(
        take_subtitle(&take, Some("Tender"), false, true),
        "Tender · Jan 1"
    );
    assert_eq!(fmt_date(&DateTime::utc_ymd(2026, 11, 23)), "Nov 23");
}

#[test]
fn a_take_dot_is_its_tint_else_the_lane_default() {
    use crate::ui::song_practice_detail::widgets::track_row::take_color;
    let mut t = vocal("t1");
    assert_eq!(take_dot_color(&t), take_color(&t));
    assert_eq!(take_dot_color(&t), Studio::default_track_color("t1"));
    t.color_value = Some(0xFF5B8DEF);
    assert_eq!(take_dot_color(&t), Color::from_rgb8(0x5B, 0x8D, 0xEF));
    let mut b = vocal("b");
    b.kind = AudioTrackKind::Accompaniment;
    assert_eq!(take_dot_color(&b), Studio::TRACK_BACKING);
}

#[test]
fn the_send_fader_maps_minus_48_to_0_db_and_its_bottom_is_off() {
    assert_eq!(send_level_at(0.0), SEND_OFF_DB);
    assert_eq!(send_level_at(-0.1), SEND_OFF_DB);
    assert_eq!(send_level_at(0.5), -24.0);
    assert_eq!(send_level_at(1.0), 0.0);
    assert_eq!(send_fader_value(0.0), 1.0);
    assert_eq!(send_fader_value(-24.0), 0.5);
    assert_eq!(send_fader_value(SEND_OFF_DB), 0.0);
    assert_eq!(fmt_send_db(SEND_OFF_DB), "-∞");
    assert_eq!(fmt_send_db(-12.5), "-12.5");
    assert_eq!(fmt_send_db(0.0), "0.0");
}

#[test]
fn the_offer_sets_never_feed_a_bus_twice() {
    let (a, b, c) = (
        FxBus::new("a", "A", TrackFx::flat()),
        FxBus::new("b", "B", TrackFx::flat()),
        FxBus::new("c", "C", TrackFx::flat()),
    );
    let targets = vec![&a, &b, &c];
    let sends = vec![TrackSend::new("a", 0.0), TrackSend::new("b", 0.0)];
    let ids = |v: Vec<&FxBus>| v.iter().map(|b| b.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(addable_targets(&sends, None, &targets)), vec!["c"]);
    assert_eq!(
        ids(retarget_options(&sends, 0, None, &targets)),
        vec!["a", "c"]
    );
    assert_eq!(
        ids(retarget_options(&sends, 1, None, &targets)),
        vec!["b", "c"]
    );
    assert!(can_add_send(&sends, None, &targets));
    assert!(!can_add_send(&sends, None, &[&a, &b]));
    // The output's bus is fed already: no send offers it.
    assert!(addable_targets(&sends, Some("c"), &targets).is_empty());
    assert!(!can_add_send(&sends, Some("c"), &targets));
    assert_eq!(
        ids(retarget_options(&sends, 0, Some("c"), &targets)),
        vec!["a"]
    );
    assert_eq!(
        ids(addable_targets(&[], Some("b"), &targets)),
        vec!["a", "c"]
    );
    assert_eq!(send_name("b", &targets), "B");
    assert_eq!(send_name("zz", &targets), "—");
    let buses = vec![Arc::new(a.clone()), Arc::new(b.clone())];
    assert_eq!(output_name(None, &buses), MASTER);
    assert_eq!(output_name(Some("b"), &buses), "B");
    assert_eq!(output_name(Some("gone"), &buses), MASTER);
}

#[test]
fn the_master_has_one_name_wherever_it_is_a_destination() {
    use crate::ui::song_practice_detail::widgets::mixer_strip::bus_name;
    // The arrange's and the mixer's name, in the inspector's Output too.
    assert_eq!(MASTER, "Master");
    assert_eq!(output_name(None, &[]), MASTER);
    assert_eq!(bus_name(&[], None), output_name(None, &[]));
}

#[test]
fn the_register_bar_splits_by_whole_tenths() {
    let reg = register();
    let w = register_widths(&reg, 1000.0);
    // Flexes 404 / 350 / 246.
    assert!((w[0] - 404.0).abs() < 0.01 && (w[1] - 350.0).abs() < 0.01);
    assert!((w.iter().sum::<f32>() - 1000.0).abs() < 0.01);
    let none = RegisterMap {
        chest_pct: 0.0,
        mix_pct: 0.0,
        head_pct: 0.0,
        ..register()
    };
    assert_eq!(register_widths(&none, 100.0), [0.0; 3]);
    assert_eq!(register_line(&reg), "chest 40 · mix 35 · head 25");
    // Whole percents of one voice: 100 in all, not 99.
    let thirds = RegisterMap {
        chest_pct: 100.0 / 3.0,
        mix_pct: 100.0 / 3.0,
        head_pct: 100.0 / 3.0,
        ..register()
    };
    assert_eq!(register_line(&thirds), "chest 34 · mix 33 · head 33");
    let [chest, mix, head] = Register::ALL.map(register_color);
    assert!((mix.r - (chest.r + head.r) / 2.0).abs() < 1e-6);
}

#[test]
fn the_range_bar_maps_the_sung_span() {
    assert_eq!(range_x(57, 57, 76, 190.0), 0.0);
    assert_eq!(range_x(76, 57, 76, 190.0), 190.0);
    assert_eq!(range_x(66, 57, 76, 190.0), 90.0);
    // Clamped, and a one-note range spans a semitone.
    assert_eq!(range_x(90, 57, 76, 190.0), 190.0);
    assert_eq!(range_x(60, 60, 60, 100.0), 0.0);
    let line = |range: &str, span: &str| Some((range.to_string(), span.to_string()));
    assert_eq!(range_line(&profile()), line("A3 – E5", "19 st"));
    // It read "A3 – A3, 0 st".
    let mut one = profile();
    one.high_midi = one.low_midi;
    assert_eq!(range_line(&one), line("A3", "one note"));
}

#[test]
fn a_metric_card_splits_its_unit_and_sits_its_reading_on_its_bar() {
    assert_eq!(split_unit("86%"), ("86", "%"));
    assert_eq!(split_unit("5.6 Hz"), ("5.6", "Hz"));
    assert_eq!(split_unit("-13 dB"), ("-13", "dB"));
    assert_eq!(split_unit("12.3"), ("12.3", ""));
    assert_eq!(split_unit("straight"), ("straight", ""));
    assert_eq!(split_unit("—"), ("—", ""));
    assert_eq!(split_unit("%"), ("%", ""));
    assert_eq!(metric_level(50.0, (0.0, 100.0)), Some(0.5));
    assert_eq!(metric_level(-15.0, (-30.0, 0.0)), Some(0.5));
    assert_eq!(metric_level(140.0, (0.0, 100.0)), Some(1.0), "clamped");
    assert_eq!(metric_level(f64::NAN, (0.0, 100.0)), None);
    let m = sung(220.0, 0.0, 0.0, 120);
    let cells = summary_cells(&m, &profile(), Some(&ltas(-15.0, -6.0)));
    let levels: Vec<Option<f32>> = cells.iter().map(|c| c.level).collect();
    // In tune 100 %, no vibrato, CPP 12.345 of 20, ring −15 of −30..0,
    // dynamics 20.4 of 40, brightness −6 of −30..0.
    assert_eq!(levels[0], Some(1.0));
    assert_eq!(levels[1], None);
    assert!((levels[2].unwrap() - 0.617).abs() < 0.001);
    assert_eq!(levels[3], Some(0.5));
    assert!((levels[4].unwrap() - 0.51).abs() < 0.001);
    assert_eq!(levels[5], Some(0.8));
    // The cards fill the dock: six a row on a wide one.
    assert_eq!(summary_columns(1400.0), 6);
    assert_eq!(summary_columns(600.0), 3);
    assert_eq!(summary_columns(300.0), 2);
}

#[test]
fn the_whole_strip_draws() {
    let buses = vec![bus("a", "Reverb"), bus("b", "Delay")];
    let mut t = with_sends(vocal("t1"), &["a"]);
    t.bus_id = Some("b".into());
    for vm in [
        Vm::new().track(t.clone()).buses(buses.clone()),
        Vm::new().track(t).buses(buses.clone()).height(200.0),
        Vm::new().bus(buses[0].clone()).buses(buses.clone()),
    ] {
        let mut sim = iced_test::Simulator::with_size(Settings::default(), WINDOW, vm.view());
        sim.snapshot(&theme::app_theme()).expect("snapshot");
    }
}

// A bus and its copy read alike in the inspector: "Long Rever…" on both the
// Send and the Output pop-ups, and "Long Reverb Hall Bus Name For T…" as
// either's title, with no tooltip. Cut in the middle, their ends tell them
// apart, and a tooltip has them whole.
#[test]
fn a_long_bus_and_its_copy_read_apart_in_the_inspector() {
    use crate::ui::core::widgets::material_tooltip::testing::shows_tip;

    let name = "Long Reverb Hall Bus Name For Testing Ellipsis";
    let copy = format!("{name} copy");
    let buses = vec![bus("a", name), bus("b", &copy)];
    let mut t = with_sends(vocal("t1"), &["b"]);
    t.bus_id = Some("a".into());
    let vm = Vm::new().track(t).buses(buses.clone());
    let cut = |vm: &Vm| -> Vec<(String, Rectangle)> {
        texts(&mut ui(), vm.view())
            .into_iter()
            .filter(|(c, _, _)| c.contains('\u{2026}') && c.starts_with("Lo"))
            .map(|(c, b, _)| (c, b))
            .collect()
    };
    let shown = cut(&vm);
    let send = shown
        .iter()
        .find(|(c, _)| c.ends_with("copy"))
        .expect("the send's target, its end kept");
    let output = shown
        .iter()
        .find(|(c, _)| c.ends_with("sis"))
        .expect("the output, its end kept");
    assert!(send.1.y < output.1.y, "{shown:?}");
    assert!(
        shows_tip(WINDOW, output.1.center(), || vm.view()),
        "the output's name whole"
    );
    // The copy selected: its title keeps its end too.
    let vm = Vm::new().bus(buses[1].clone()).buses(buses);
    let shown = cut(&vm);
    assert!(
        shown.iter().any(|(c, b)| c.ends_with("copy") && b.y < 60.0),
        "the title: {shown:?}"
    );
}

// ------------------------------------------------------- from the keyboard

// No key moved the inspector's volume, its pan or a send's level.
#[test]
fn the_keys_move_the_volume_the_pan_and_a_sends_level() {
    use crate::ui::core::widgets::focus_ring::testing::{key, shift};
    use crate::ui::core::widgets::focus_ring::RUN_END;
    use crate::ui::core::widgets::focus_traversal::page_scope;
    use crate::ui::core::widgets::focus_traversal::testing::Window;
    use iced::keyboard::key::Named;

    let mut take = with_sends(vocal("t1"), &["a"]);
    (take.volume, take.pan) = (0.5, 0.0);
    take.sends[0].level_db = -47.5;
    let vm = Vm::new().track(take).buses(vec![bus("a", "Reverb")]);
    let mut ui = ui();
    let volume = bounds(&mut ui, &vm, "\u{2212}6.0 dB");
    let right = volume.x + volume.width - FOOTER_DB_WIDTH - 10.0;
    // The knob is the footer's third, after M and S, 10 px apart.
    let knob = Point::new(14.0 + 2.0 * (22.0 + 10.0) + 12.0, volume.center_y());
    let send = bounds(&mut ui, &vm, "Reverb").center_y() + 11.0 + 12.0;
    let send = Point::new(14.0 + 62.0 + 8.0 + 20.0, send);

    let mut window = Window::new(WINDOW, || page_scope(vm.view()));
    window.reach(send);
    let level = |sent: Vec<Message>| send_levels(&sent);
    let near = |sent: &[f64], to: f64| matches!(sent, [at] if (at - to).abs() < 1e-4);
    // By as much as every fader; under its last, off.
    assert!(near(&level(window.does(key(Named::ArrowUp))), -47.0));
    assert!(near(&level(window.does(shift(Named::ArrowUp))), -45.0));
    assert_eq!(level(window.does(key(Named::ArrowDown))), [SEND_OFF_DB]);
    assert_eq!(level(window.does(key(Named::End))), [0.0]);
    assert_eq!(window.wait(4 * RUN_END), [], "the key is held down");
    window.reach(knob);
    let mut sent = window.does(key(Named::ArrowLeft));
    sent.extend(window.wait(10 * RUN_END));
    let pan = Message::SetTrackPanLive {
        track_id: "t1".into(),
        pan: -0.01,
    };
    assert_eq!(sent, [pan, Message::CommitTrackVolume]);
    window.reach(Point::new(right - 7.0, volume.center_y()));
    let sent = window.does(key(Named::ArrowUp));
    let [Message::SetTrackVolumeLive { volume, .. }] = &sent[..] else {
        panic!("{sent:?}");
    };
    assert_eq!(footer_db(*volume), "\u{2212}6.0 dB");
    let sent = window.does(key(Named::Home));
    let [Message::SetTrackVolumeLive { volume, .. }] = &sent[..] else {
        panic!("{sent:?}");
    };
    assert_eq!(*volume, 0.0);
}

// Nor could the inspector's dB or a send's be typed.
#[test]
fn the_volume_and_a_sends_level_can_be_typed() {
    use crate::ui::core::widgets::focus_ring::testing::{key, typed};
    use crate::ui::core::widgets::focus_traversal::page_scope;
    use crate::ui::core::widgets::focus_traversal::testing::Window;
    use iced::keyboard::key::Named;

    let mut take = with_sends(vocal("t1"), &["a"]);
    take.volume = 0.5;
    take.sends[0].level_db = -7.5;
    let vm = Vm::new().track(take).buses(vec![bus("a", "Reverb")]);
    let mut ui = ui();
    let volume = bounds(&mut ui, &vm, "\u{2212}6.0 dB");
    let send = bounds(&mut ui, &vm, "\u{2212}7.5 dB").center();
    let mut window = Window::new(WINDOW, || page_scope(vm.view()));
    for (text, to) in [("-12", -12.0), ("+3 dB", 0.0), ("-60", SEND_OFF_DB)] {
        let sent = window.type_over(send, text);
        assert!(matches!(&send_levels(&sent)[..], [level] if (level - to).abs() < 1e-9));
        assert_eq!(sent[1..], [Message::CommitFx], "{text}");
    }
    let of = |sent: &[Message]| match sent {
        [Message::SetTrackVolumeLive { volume, .. }, Message::CommitTrackVolume] => {
            footer_db(*volume)
        }
        _ => panic!("{sent:?}"),
    };
    assert_eq!(
        of(&window.type_over(volume.center(), "-12,5")),
        "\u{2212}12.5 dB"
    );
    assert_eq!(of(&window.type_over(volume.center(), "9")), "0.0 dB");
    // From the slider, by Return.
    window.reach(Point::new(volume.x - 20.0, volume.center_y()));
    window.does(key(Named::Enter));
    for key in typed("-3") {
        window.does(key);
    }
    assert_eq!(of(&window.does(key(Named::Enter))), "\u{2212}3.0 dB");
}
