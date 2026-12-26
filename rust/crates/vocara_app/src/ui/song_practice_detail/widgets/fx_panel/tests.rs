// The FX panel is the whole insert chain for a take OR a bus — nine plugins,
// each with a header toggle and (when on) its own editor.
//
// What matters here is the DISPATCH: the same panel drives a track through
// setTrackFxLive/reorderTrackInserts and a bus through setBusFxLive/
// reorderBusInserts. A wire crossed between those two paths edits the wrong
// channel, which is invisible to every layer below. (Ported from Dart's
// fx_panel_test, the FX panel's part of left_panel_test, and the analyzer
// and meter halves of the playhead-repaint tests.)

use std::time::Duration;

use iced::time::Instant;
use iced::widget::container;
use iced::{window, Point, Rectangle, Size};
use vocara_model::models::audio_fx::{CompSettings, FxKind, TrackFx, SEND_OFF_DB};
use vocara_model::models::fx_presets::FxPresets;

use super::chain::{reorder_target, reordered};
use super::eq::*;
use super::*;
use crate::ui::core::widgets::animated::testing as anim;
use crate::ui::core::widgets::gesture::testing::{
    assert_goes_on, assert_same_when_scrolled, hand_in,
};
use crate::ui::core::widgets::pan_zoom::testing as pan_zoom;
use crate::ui::song_practice_detail::widgets::mixer_shared::testing::*;

/// The inspector's content width (its 264 px less its 1 px border), tall
/// enough that the whole chain lays out.
const W: f32 = 263.0;
const SIZE: Size = Size::new(W, 4000.0);

fn track(fx: Option<&TrackFx>) -> FxPanel<'_> {
    FxPanel::new(FxTarget::Track { id: "t1", fx })
}

fn bus(fx: &TrackFx) -> FxPanel<'_> {
    FxPanel::new(FxTarget::Bus { id: "busA", fx })
}

fn view(panel: FxPanel<'_>) -> Element<'_, Message> {
    container(panel.view()).width(W).height(SIZE.height).into()
}

fn with(f: impl FnOnce(&mut TrackFx)) -> TrackFx {
    let mut fx = TrackFx::flat();
    f(&mut fx);
    fx
}

/// The module's side padding.
const PAD: f32 = 14.0;

/// The power button of the module titled `title`: after the module's
/// padding, the handle's 6 px dots and an 8 px gap, 18 px across.
fn toggle_for(ui: &mut iced_test::Simulator<'_, Message>, title: &str) -> Point {
    let header = text_at(ui, title, 0).unwrap_or_else(|| panic!("{title} header"));
    Point::new(PAD + 6.0 + 8.0 + 9.0, header.center_y())
}

/// The slider labelled `label`: on its track (between the 62 px label and
/// the 54 px value, 8 px from each, inside the module's padding).
fn slider_at(ui: &mut iced_test::Simulator<'_, Message>, label: &str, fraction: f32) -> Point {
    let row = text_at(ui, label, 0).unwrap_or_else(|| panic!("{label} slider"));
    let (left, right) = (PAD + 62.0 + 8.0, W - PAD - 54.0 - 8.0);
    Point::new(left + (right - left) * fraction, row.center_y())
}

/// The EQ graph's well, under its module's header.
fn eq_box(ui: &mut iced_test::Simulator<'_, Message>) -> Rectangle {
    let header = text_at(ui, "Equalizer", 0).expect("the EQ header");
    let top = header.center_y() + MODULE_HEADER / 2.0 + EQ_GAP;
    Rectangle::new(Point::new(PAD, top), Size::new(W - 2.0 * PAD, EQ_HEIGHT))
}

/// A drag handle's dots, on the module titled `title`.
fn handle_for(ui: &mut iced_test::Simulator<'_, Message>, title: &str) -> Point {
    let header = text_at(ui, title, 0).unwrap_or_else(|| panic!("{title} header"));
    Point::new(PAD + 3.0, header.center_y())
}

fn commits(messages: &[Message]) -> usize {
    messages.iter().filter(|m| **m == Message::CommitFx).count()
}

fn track_edits(messages: &[Message]) -> Vec<TrackFx> {
    messages
        .iter()
        .filter_map(|m| match m {
            Message::SetTrackFxLive { id, fx } => {
                assert_eq!(id, "t1");
                Some(fx.clone())
            }
            _ => None,
        })
        .collect()
}

fn bus_edits(messages: &[Message]) -> Vec<(String, TrackFx)> {
    messages
        .iter()
        .filter_map(|m| match m {
            Message::SetBusFxLive { id, fx } => Some((id.clone(), fx.clone())),
            _ => None,
        })
        .collect()
}

// ------------------------------------------------------------ the readouts

#[test]
fn small_rates_and_times_keep_a_decimal_in_their_readout() {
    // The doubler's 0.6 Hz default read "1 Hz"; a 0.2 ms attack "0 ms".
    assert_eq!(fx_value_label(0.6, "Hz"), "0.60 Hz");
    assert_eq!(fx_value_label(4.0, "Hz"), "4.0 Hz");
    assert_eq!(fx_value_label(0.2, "ms"), "0.2 ms");
    assert_eq!(fx_value_label(120.0, "Hz"), "120 Hz");
    assert_eq!(fx_value_label(2500.0, "Hz"), "2.5 kHz");
    assert_eq!(fx_value_label(40.0, "ms"), "40 ms");
    // The other units, with a true minus sign.
    assert_eq!(fx_value_label(4.0, ":1"), "4.0 : 1");
    assert_eq!(fx_value_label(-18.4, "dB"), "\u{2212}18.4 dB");
    assert_eq!(fx_value_label(-0.04, "dB"), "0.0 dB");
    assert_eq!(fx_value_label(0.255, ""), "26%");
}

/// Each slider's label, value, unit and ends, as the panel gives them, from
/// the top of the panel down but for the EQ's bands.
fn sliders(fx: &TrackFx) -> [(&'static str, f64, &'static str, f64, f64); 24] {
    let (c, d, g) = (fx.comp, fx.de_esser, fx.gate);
    let (e, s, o, l, r) = (fx.delay, fx.saturation, fx.doubler, fx.limiter, fx.reverb);
    [
        ("Threshold", c.threshold_db, "dB", -48.0, 0.0),
        ("Ratio", c.ratio, ":1", 1.0, 12.0),
        ("Makeup", c.makeup_db, "dB", 0.0, 18.0),
        ("Frequency", d.freq, "Hz", 2000.0, 16000.0),
        ("Threshold", d.threshold_db, "dB", -60.0, 0.0),
        ("Range", d.range_db, "dB", 0.0, 24.0),
        ("Threshold", g.threshold_db, "dB", -80.0, 0.0),
        ("Range", g.range_db, "dB", 0.0, 80.0),
        ("Attack", g.attack_ms, "ms", 0.1, 50.0),
        ("Release", g.release_ms, "ms", 10.0, 500.0),
        ("Time", e.time_ms, "ms", 1.0, 1500.0),
        ("Feedback", e.feedback, "", 0.0, 0.95),
        ("Mix", e.mix, "", 0.0, 1.0),
        ("Drive", s.drive_db, "dB", 0.0, 36.0),
        ("Mix", s.mix, "", 0.0, 1.0),
        ("Delay", o.delay_ms, "ms", 1.0, 50.0),
        ("Depth", o.depth_ms, "ms", 0.0, 20.0),
        ("Rate", o.rate_hz, "Hz", 0.05, 8.0),
        ("Mix", o.mix, "", 0.0, 1.0),
        ("Ceiling", l.ceiling_db, "dB", -12.0, 0.0),
        ("Release", l.release_ms, "ms", 1.0, 500.0),
        ("Size", r.room_size, "", 0.0, 1.0),
        ("Damping", r.damping, "", 0.0, 1.0),
        ("Mix", r.wet, "", 0.0, 1.0),
    ]
}

// The limiter's ceiling read "0 dB" at its default of -0.3 dB, and the
// doubler's slowest rate, 0.05 Hz, "0.1 Hz".
#[test]
fn every_effect_reads_its_defaults_its_presets_and_its_sliders_ends_as_they_are() {
    // The number a readout says.
    let said = |readout: &str| -> f64 {
        let number: String = readout
            .replace('\u{2212}', "-")
            .chars()
            .take_while(|c| c.is_ascii_digit() || "-.".contains(*c))
            .collect();
        let n: f64 = number.parse().expect(readout);
        match readout {
            r if r.contains("kHz") => n * 1000.0,
            r if r.ends_with('%') => n / 100.0,
            _ => n,
        }
    };
    let vocal = FxPresets::vocal().into_iter().map(|p| (p.name, p.fx));
    let reverb = FxPresets::reverb()
        .into_iter()
        .map(|p| (p.name, with(|fx| fx.reverb = p.reverb)));
    for (name, fx) in [("Flat", TrackFx::flat())]
        .into_iter()
        .chain(vocal)
        .chain(reverb)
    {
        for (label, value, unit, min, max) in sliders(&fx) {
            for v in [value, min, max] {
                let readout = fx_value_label(v, unit);
                assert!(
                    (said(&readout) - v).abs() < 1e-9,
                    "{name}, {label} at {v}: {readout}"
                );
            }
        }
    }
    // The widest fit their column.
    let fx = with(|fx| {
        fx.gate_on = true;
        fx.gate.threshold_db = -58.8;
    });
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    let readout = text_at(&mut ui, "\u{2212}58.8 dB", 0).expect("its readout");
    assert!(
        readout.height < 20.0 && readout.width <= 54.0,
        "{readout:?}"
    );
}

#[test]
fn the_gr_readout_reads_the_reduction_as_a_cut() {
    assert_eq!(gr_readout(0.0), "0.0");
    assert_eq!(gr_readout(0.049), "0.0");
    assert_eq!(gr_readout(6.0), "-6.0");
    assert_eq!(gr_readout(12.34), "-12.3");
    // The compressor's badge reads it with a true minus sign.
    assert_eq!(gr_badge(0.0), "GR 0.0 dB");
    assert_eq!(gr_badge(2.1), "GR \u{2212}2.1 dB");
    // No reading is a dash: it read "-NaN", "GR -NaN dB".
    for none in [f64::NAN, f64::INFINITY] {
        assert_eq!(gr_readout(none), "\u{2014}");
        assert_eq!(gr_badge(none), "GR \u{2014}");
    }
}

#[test]
fn the_badges_read_the_bands_and_a_bypassed_module() {
    let fx = with(|fx| fx.eq_on = true);
    let enabled = fx.eq.iter().filter(|b| b.enabled).count();
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    assert!(text_at(&mut ui, &bands_badge(&fx.eq), 0).is_some());
    assert_eq!(bands_badge(&fx.eq), format!("{enabled} bands"));
    // Every other module of the flat chain is off.
    let mut bypassed = 0;
    while text_at(&mut ui, BYPASSED, bypassed).is_some() {
        bypassed += 1;
    }
    assert_eq!(bypassed, FxKind::VALUES.len() - 1);
}

#[test]
fn the_preset_reads_the_chain_it_is_else_custom() {
    assert_eq!(current_preset(&TrackFx::flat()), Some("Flat"));
    let custom = with(|fx| fx.comp_on = true);
    assert_eq!(current_preset(&custom), None);
    let mut ui = simulator(SIZE, view(track(Some(&custom))));
    // "Custom", not "None": no menu item reads "None".
    assert_eq!(CUSTOM, "Custom");
    assert!(text_at(&mut ui, CUSTOM, 0).is_some());
    assert!(text_at(&mut ui, "None", 0).is_none());
    // A preset in another plugin order is still that preset.
    let mut warm = FxPresets::vocal()[1].fx.clone();
    warm.order.reverse();
    assert_eq!(current_preset(&warm), Some(FxPresets::vocal()[1].name));
}

/// The check glyph a menu's current item ends with.
fn check() -> String {
    char::from(crate::ui::core::icons::Icon::Check).to_string()
}

#[test]
fn the_preset_menu_checks_the_current_preset_and_reopens_showing_it() {
    let warm = FxPresets::vocal()[1].fx.clone();
    let mut ui = simulator(Size::new(W, 900.0), view(track(Some(&warm))));
    let popup = text_at(&mut ui, "Warm Lead", 0).expect("the preset pop-up");
    ui.click(nth("Warm Lead", 0)).expect("the preset pop-up");
    assert_eq!(count(&mut ui, &check()), 1, "the current preset's check");
    // The check sits on Warm Lead's row (the pop-up's own text is first),
    // level with its name, in a column of its own clear of the description:
    // at the description's end it read as part of it ("…bypassed,✓").
    let row = text_at(&mut ui, "Warm Lead", 1).expect("Warm Lead's row");
    let next = text_at(&mut ui, FxPresets::vocal()[2].name, 0).expect("the next row");
    let mark = text_at(&mut ui, &check(), 0).expect("the check");
    assert!(row.y < mark.center_y() && mark.center_y() < next.y);
    assert!(
        (mark.center_y() - row.center_y()).abs() < 2.0,
        "{mark:?} level with {row:?}"
    );
    let description =
        text_at(&mut ui, FxPresets::vocal()[1].description, 0).expect("its description");
    assert!(
        description.x + description.width <= mark.x - 8.0,
        "{description:?} clear of {mark:?}"
    );
    // Where a row shows, its list's scroll taken in.
    let shown = |ui: &mut iced_test::Simulator<'_, Message>, label: &str| {
        ui.find(nth(label, 0))
            .ok()
            .and_then(|t| t.visible_bounds())
            .map(|b| b.y)
    };
    let probe = FxPresets::vocal()[4].name;
    let at_top = shown(&mut ui, probe).expect("a row the list shows");
    // Scroll the list down, close it, and open it again.
    ui.point_at(Point::new(W / 2.0, row.center_y()));
    let _ = ui.simulate([wheel(0.0, -2.0)]);
    let scrolled = shown(&mut ui, probe).expect("still shown");
    assert!(
        scrolled < at_top,
        "the list scrolled ({scrolled} vs {at_top})"
    );
    let _ = ui.tap_key(iced::keyboard::key::Named::Escape);
    assert!(shown(&mut ui, probe).is_none(), "closed");
    ui.point_at(popup.center());
    let _ = ui.simulate([press(), release()]);
    assert_eq!(
        shown(&mut ui, probe),
        Some(at_top),
        "the menu opens where it shows Warm Lead, not where it was scrolled"
    );

    // A current preset far down the list: the menu opens scrolled to it.
    // (Opened at its top, Telephone was checked out of sight.)
    let telephone = FxPresets::vocal()
        .into_iter()
        .find(|p| p.name == "Telephone")
        .expect("Telephone");
    let mut ui = simulator(Size::new(W, 900.0), view(track(Some(&telephone.fx))));
    ui.click(nth("Telephone", 0)).expect("the preset pop-up");
    let shown_row = ui
        .find(nth("Telephone", 1))
        .ok()
        .and_then(|t| t.visible_bounds())
        .expect("Telephone's row in view");
    let whole = text_at(&mut ui, "Telephone", 1).expect("its row");
    assert_eq!(shown_row.height, whole.height, "whole, not cut at an edge");
    let mark = text_at(&mut ui, &check(), 0).expect("the check");
    assert!((mark.center_y() - whole.center_y()).abs() < 2.0);
}

#[test]
fn the_space_pop_up_reads_the_space_chosen_else_custom() {
    let hall = FxPresets::reverb()
        .into_iter()
        .find(|p| p.name == "Hall")
        .expect("Hall")
        .reverb;
    let label = |reverb, kept: &[ReverbSettings]| space_label(reverb, kept);
    assert_eq!(label(&hall, &[]), ("Hall".to_string(), false));
    assert_eq!(
        label(&ReverbSettings::DEFAULT, &[]),
        (NO_SPACE.to_string(), true)
    );
    let edited = ReverbSettings {
        room_size: 0.7,
        ..hall
    };
    assert_eq!(label(&edited, &[]), (CUSTOM.to_string(), true));
    // Kept by the menu, it is one of its items; edited on, a second one.
    assert_eq!(label(&edited, &[edited]), (CUSTOM.to_string(), false));
    let further = ReverbSettings { wet: 0.9, ..edited };
    assert_eq!(label(&further, &[edited]), ("Custom 2".to_string(), true));
    // On the panel: the pop-up reads the space, and its menu checks it.
    let fx = with(|fx| {
        fx.reverb_on = true;
        fx.reverb = hall;
    });
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    assert!(text_at(&mut ui, NO_SPACE, 0).is_none());
    ui.click(nth("Hall", 0)).expect("the Space pop-up");
    assert!(text_at(&mut ui, "Karaoke", 0).is_some(), "the menu is open");
    assert_eq!(count(&mut ui, &check()), 1, "the chosen space's check");
    let fx = with(|fx| {
        fx.reverb_on = true;
        fx.reverb = edited;
    });
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    assert!(text_at(&mut ui, CUSTOM, 0).is_some());
}

#[test]
fn switching_on_a_silent_effect_makes_it_heard() {
    for (title, mix) in [
        ("Delay", AUDIBLE_DELAY_MIX),
        ("Saturation", AUDIBLE_SATURATION_MIX),
        ("Doubler", AUDIBLE_DOUBLER_MIX),
    ] {
        let mut ui = simulator(SIZE, view(track(None)));
        let at = toggle_for(&mut ui, title);
        ui.point_at(at);
        let _ = ui.simulate([press(), release()]);
        let edits = track_edits(&ui.into_messages().collect::<Vec<_>>());
        assert_eq!(edits.len(), 1, "{title}");
        let e = &edits[0];
        let (on, got) = match title {
            "Delay" => (e.delay_on, e.delay.mix),
            "Saturation" => (e.saturation_on, e.saturation.mix),
            _ => (e.doubler_on, e.doubler.mix),
        };
        assert!(on, "{title} on");
        assert_eq!(got, mix, "{title} switched on at an audible Mix");
        assert!(mix > 0.0);
    }
    // A Mix of the user's own stays as it is, on and off.
    let set = with(|fx| fx.delay.mix = 0.6);
    let mut ui = simulator(SIZE, view(track(Some(&set))));
    let at = toggle_for(&mut ui, "Delay");
    ui.point_at(at);
    let _ = ui.simulate([press(), release()]);
    let edits = track_edits(&ui.into_messages().collect::<Vec<_>>());
    assert_eq!(edits[0].delay.mix, 0.6);
    let on = with(|fx| fx.saturation_on = true);
    let mut ui = simulator(SIZE, view(track(Some(&on))));
    let at = toggle_for(&mut ui, "Saturation");
    ui.point_at(at);
    let _ = ui.simulate([press(), release()]);
    let edits = track_edits(&ui.into_messages().collect::<Vec<_>>());
    assert!(!edits[0].saturation_on);
    assert_eq!(edits[0].saturation.mix, 0.0, "switching off leaves the Mix");
}

// ------------------------------------------------------------- the chain

#[test]
fn renders_every_insert_header_for_a_take_with_no_fx_yet() {
    let mut ui = simulator(SIZE, view(track(None)));
    for title in [
        "Equalizer",
        "Compressor",
        "De-esser",
        "Gate",
        "Delay",
        "Saturation",
        "Doubler",
        "Limiter",
        "Reverb",
    ] {
        assert!(
            text_at(&mut ui, title, 0).is_some(),
            "{title} header missing"
        );
    }
}

#[test]
fn a_track_toggle_edits_the_track_and_commits() {
    let mut ui = simulator(SIZE, view(track(None)));
    let at = toggle_for(&mut ui, "Equalizer");
    ui.point_at(at);
    let _ = ui.simulate([press(), release()]);
    let messages: Vec<_> = ui.into_messages().collect();
    let edits = track_edits(&messages);
    assert_eq!(edits.len(), 1);
    assert!(edits[0].eq_on);
    assert!(
        bus_edits(&messages).is_empty(),
        "a take must not edit a bus"
    );
    // A toggle is a committed edit, not a drag: the live edit, then the
    // commit.
    assert_eq!(messages.last(), Some(&Message::CommitFx));
    assert_eq!(commits(&messages), 1);
}

#[test]
fn a_bus_toggle_edits_the_bus_and_commits() {
    let fx = TrackFx::flat();
    let mut ui = simulator(SIZE, view(bus(&fx)));
    let at = toggle_for(&mut ui, "Compressor");
    ui.point_at(at);
    let _ = ui.simulate([press(), release()]);
    let messages: Vec<_> = ui.into_messages().collect();
    let edits = bus_edits(&messages);
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].0, "busA");
    assert!(edits[0].1.comp_on);
    assert!(
        !messages
            .iter()
            .any(|m| matches!(m, Message::SetTrackFxLive { .. })),
        "a bus must not edit a take"
    );
    assert_eq!(commits(&messages), 1);
}

#[test]
fn toggling_an_insert_on_reveals_its_editor_off_hides_it() {
    // The compressor's editor is the only place these labels appear.
    let on = with(|fx| fx.comp_on = true);
    let mut ui = simulator(SIZE, view(track(Some(&on))));
    assert!(text_at(&mut ui, "Ratio", 0).is_some());
    assert!(text_at(&mut ui, "Makeup", 0).is_some());

    let off = TrackFx::flat();
    let mut ui = simulator(SIZE, view(track(Some(&off))));
    assert!(text_at(&mut ui, "Ratio", 0).is_none());
    assert!(text_at(&mut ui, "Makeup", 0).is_none());
}

#[test]
fn every_insert_editor_renders_with_its_plugin_on() {
    // All nine editors laid out at once.
    let fx = with(|fx| {
        fx.eq_on = true;
        fx.comp_on = true;
        fx.de_esser_on = true;
        fx.gate_on = true;
        fx.delay_on = true;
        fx.saturation_on = true;
        fx.doubler_on = true;
        fx.limiter_on = true;
        fx.reverb_on = true;
    });
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    for label in [
        "Threshold",
        "Ratio",
        "Makeup",
        "GR 0.0 dB",
        "Frequency",
        "Range",
        "Attack",
        "Release",
        "Time",
        "Feedback",
        "Drive",
        "Depth",
        "Rate",
        "Ceiling",
        "Space",
        "Space…",
        "Size",
        "Damping",
    ] {
        assert!(text_at(&mut ui, label, 0).is_some(), "{label} missing");
    }
    // The defaults' readouts, in their units.
    assert!(
        text_at(&mut ui, "0.60 Hz", 0).is_some(),
        "the doubler's rate"
    );
}

#[test]
fn choosing_a_preset_replaces_the_chain_but_keeps_the_order() {
    let mut custom = vec![FxKind::Comp, FxKind::Eq];
    custom.extend_from_slice(&FxKind::VALUES[2..]);
    let fx = with(|fx| {
        fx.order = custom.clone();
        fx.send_db = -12.0;
    });
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    ui.click(nth(CUSTOM, 0)).expect("the preset pop-up");
    let preset = &FxPresets::vocal()[0];
    ui.click(nth(preset.name, 0)).expect("the first preset");
    let messages: Vec<_> = ui.into_messages().collect();
    let edits = track_edits(&messages);
    assert_eq!(edits.len(), 1);
    // A preset is tone, not the user's plugin order.
    assert_eq!(edits[0].order, custom);
    // The legacy reverb send nothing else can clear goes with the chain.
    assert_eq!(edits[0].send_db, SEND_OFF_DB);
    assert_eq!(
        TrackFx {
            order: FxKind::VALUES.to_vec(),
            ..edits[0].clone()
        },
        preset.fx
    );
    assert_eq!(commits(&messages), 1);
}

/// The one message in `messages` that keeps a chain.
fn kept_chain(messages: &[Message]) -> Option<(String, TrackFx)> {
    let mut kept = messages.iter().filter_map(|m| match m {
        Message::KeepChain { id, fx } => Some((id.clone(), fx.clone())),
        _ => None,
    });
    let first = kept.next();
    assert!(kept.next().is_none(), "kept once");
    first
}

#[test]
fn a_preset_picked_over_a_chain_of_ones_own_keeps_it() {
    // It took its place for good: there is no undo, and it was saved.
    let own = with(|fx| fx.comp_on = true);
    for on_bus in [false, true] {
        let panel = if on_bus { bus(&own) } else { track(Some(&own)) };
        let mut ui = simulator(SIZE, view(panel));
        ui.click(nth(CUSTOM, 0)).expect("the preset pop-up");
        ui.click(nth("Flat", 0)).expect("Flat");
        let messages: Vec<_> = ui.into_messages().collect();
        let id = if on_bus { "busA" } else { "t1" };
        assert_eq!(
            messages.first(),
            Some(&Message::KeepChain {
                id: id.into(),
                fx: own.clone()
            }),
            "kept before it goes"
        );
        assert_eq!(commits(&messages), 1);
    }
    // A preset picked over a preset leaves nothing to go back to.
    let mut ui = simulator(SIZE, view(track(None)));
    ui.click(nth("Flat", 0)).expect("the preset pop-up");
    ui.click(nth("Warm Lead", 0)).expect("Warm Lead");
    let messages: Vec<_> = ui.into_messages().collect();
    assert_eq!(kept_chain(&messages), None);
    assert_eq!(track_edits(&messages).len(), 1);
}

#[test]
fn the_preset_menu_goes_back_to_the_chains_of_ones_own() {
    let own = with(|fx| fx.comp_on = true);
    let kept = [own.clone()];
    // On a preset: the kept chain is the menu's first item.
    let flat = TrackFx::flat();
    let mut ui = simulator(
        SIZE,
        view(FxPanel {
            kept_chains: &kept,
            ..track(Some(&flat))
        }),
    );
    ui.click(nth("Flat", 0)).expect("the preset pop-up");
    let custom = text_at(&mut ui, CUSTOM, 0).expect("the way back");
    let first = text_at(&mut ui, "Flat", 1).expect("the first preset");
    assert!(custom.y < first.y);
    ui.click(nth(CUSTOM, 0)).expect("Custom");
    let messages: Vec<_> = ui.into_messages().collect();
    assert_eq!(track_edits(&messages), kept);
    assert_eq!(kept_chain(&messages), None, "a preset is no loss");
    assert_eq!(commits(&messages), 1);

    // On it: the pop-up reads it, and it is checked.
    let mut ui = simulator(
        SIZE,
        view(FxPanel {
            kept_chains: &kept,
            ..track(Some(&own))
        }),
    );
    ui.click(nth(CUSTOM, 0)).expect("the preset pop-up");
    let row = text_at(&mut ui, CUSTOM, 1).expect("Custom's row");
    let mark = text_at(&mut ui, &check(), 0).expect("the check");
    assert!((mark.center_y() - row.center_y()).abs() < 2.0);
    ui.click(nth("Flat", 0)).expect("Flat");
    let messages: Vec<_> = ui.into_messages().collect();
    assert_eq!(kept_chain(&messages), None, "kept already");

    // A preset edited on is another chain of one's own: the first is still
    // there, and it is kept too as it is replaced.
    let edited = with(|fx| fx.eq_on = true);
    let mut ui = simulator(
        SIZE,
        view(FxPanel {
            kept_chains: &kept,
            ..track(Some(&edited))
        }),
    );
    ui.click(nth("Custom 2", 0)).expect("the preset pop-up");
    ui.click(nth(CUSTOM, 0)).expect("Custom");
    let messages: Vec<_> = ui.into_messages().collect();
    assert_eq!(kept_chain(&messages), Some(("t1".into(), edited)));
    assert_eq!(track_edits(&messages), [own]);
}

#[test]
fn a_space_picked_over_a_reverb_of_ones_own_can_be_taken_back() {
    let own = ReverbSettings {
        room_size: 0.7,
        ..ReverbSettings::DEFAULT
    };
    let reverbed = |reverb| {
        with(|fx| {
            fx.reverb_on = true;
            fx.reverb = reverb;
        })
    };
    let fx = reverbed(own);
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    // The preset pop-up reads "Custom" too, and is first.
    ui.click(nth(CUSTOM, 1)).expect("the Space pop-up");
    ui.click(nth("Hall", 0)).expect("Hall");
    let messages: Vec<_> = ui.into_messages().collect();
    assert_eq!(
        messages.first(),
        Some(&Message::KeepSpace {
            id: "t1".into(),
            reverb: own
        })
    );
    let hall = track_edits(&messages).remove(0);
    let kept = [own];
    let mut ui = simulator(
        SIZE,
        view(FxPanel {
            kept_spaces: &kept,
            ..track(Some(&hall))
        }),
    );
    ui.click(nth("Hall", 0)).expect("the Space pop-up");
    ui.click(nth(CUSTOM, 1)).expect("Custom");
    let messages: Vec<_> = ui.into_messages().collect();
    assert_eq!(track_edits(&messages), [fx]);
    assert_eq!(messages.len(), 2, "Hall is no loss: {messages:?}");
    // The untouched defaults are nobody's work.
    let fx = reverbed(ReverbSettings::DEFAULT);
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    ui.click(nth(NO_SPACE, 0)).expect("the Space pop-up");
    ui.click(nth("Hall", 0)).expect("Hall");
    assert_eq!(ui.into_messages().count(), 2, "the edit and its commit");
}

#[test]
fn the_preset_menu_lists_every_preset_with_its_description() {
    let mut ui = simulator(SIZE, view(track(None)));
    // The flat chain is the "Flat" preset.
    ui.click(nth("Flat", 0)).expect("the preset pop-up");
    for p in FxPresets::vocal() {
        assert!(text_at(&mut ui, p.name, 0).is_some(), "{}", p.name);
        assert!(text_at(&mut ui, p.description, 0).is_some(), "{}", p.name);
    }
    // Escape closes it, picking nothing.
    let _ = ui.tap_key(iced::keyboard::key::Named::Escape);
    assert!(text_at(&mut ui, FxPresets::vocal()[1].name, 0).is_none());
    assert!(ui.into_messages().next().is_none());
}

#[test]
fn a_reverb_space_replaces_the_reverb_and_commits() {
    let fx = with(|fx| fx.reverb_on = true);
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    ui.click(nth("Space…", 0)).expect("the space dropdown");
    ui.click(nth("Hall", 0)).expect("Hall");
    let messages: Vec<_> = ui.into_messages().collect();
    let edits = track_edits(&messages);
    let hall = FxPresets::reverb()
        .into_iter()
        .find(|p| p.name == "Hall")
        .expect("Hall");
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].reverb, hall.reverb);
    assert_eq!(commits(&messages), 1);
}

#[test]
fn dragging_a_handle_reorders_the_take_chain() {
    let mut ui = simulator(SIZE, view(track(None)));
    let handle = handle_for(&mut ui, "Equalizer");
    // Down past the compressor's middle (each bypassed module is 45 px
    // tall: its padding, its header and its hairline).
    drive(
        &mut ui,
        &drag_steps(
            handle,
            &[
                Point::new(handle.x, handle.y + 25.0),
                Point::new(handle.x, handle.y + 50.0),
            ],
        ),
    );
    let messages: Vec<_> = ui.into_messages().collect();
    let mut expected = vec![FxKind::Comp, FxKind::Eq];
    expected.extend_from_slice(&FxKind::VALUES[2..]);
    assert_eq!(
        messages,
        vec![Message::ReorderTrackInserts {
            id: "t1".into(),
            order: expected
        }]
    );
}

#[test]
fn dragging_a_handle_reorders_the_bus_chain_and_a_short_drag_nothing() {
    let fx = TrackFx::flat();
    let mut ui = simulator(SIZE, view(bus(&fx)));
    let handle = handle_for(&mut ui, "Limiter");
    // Up past the doubler's and the saturation's middles.
    drive(
        &mut ui,
        &drag_steps(handle, &[Point::new(handle.x, handle.y - 110.0)]),
    );
    let messages: Vec<_> = ui.into_messages().collect();
    let order = reordered(&FxKind::VALUES, 7, 5);
    assert_eq!(
        messages,
        vec![Message::ReorderBusInserts {
            id: "busA".into(),
            order
        }]
    );

    // Dropped where it started: nothing to report.
    let mut ui = simulator(SIZE, view(bus(&fx)));
    drive(
        &mut ui,
        &drag_steps(handle, &[Point::new(handle.x, handle.y + 6.0)]),
    );
    assert!(ui.into_messages().next().is_none());
}

#[test]
fn a_dragged_module_hides_the_one_it_is_carried_over() {
    use crate::ui::core::widgets::animated::testing as anim;

    let handle = handle_for(&mut simulator(SIZE, view(track(None))), "Equalizer");
    // The rows from 14 to 23 under the EQ's header middle: at rest, the
    // compressor's power button and name (its header 45 under the EQ's).
    let band = |w: &anim::Frames| {
        w.ink(
            Point::new(0.0, handle.y + 34.0),
            Point::new(W, handle.y + 43.0),
        )
    };
    let mut window = anim::Frames::new(SIZE);
    let t0 = Instant::now();
    window.point_at(handle);
    window.frame(view(track(None)), &[press()], t0);
    assert!(band(&window) > 0x40, "the compressor's header shows");
    // The EQ carried 20 down (short of the compressor's middle, so that
    // stays put): its bottom padding now lies over that band.
    window.point_at(Point::new(handle.x, handle.y + 20.0));
    window.frame(view(track(None)), &[], t0 + 16 * anim::MS);
    let [r, g, b, _] = Studio::PANEL.into_rgba8();
    assert!(
        band(&window) <= r.max(g).max(b),
        "only the dragged module's own fill shows"
    );
}

#[test]
fn the_drop_lands_where_the_dragged_cards_middle_is() {
    let heights = [36.0, 36.0, 120.0, 36.0];
    // Barely moved: stays.
    assert_eq!(reorder_target(&heights, 0, 5.0), 0);
    // Past the next card's middle.
    assert_eq!(reorder_target(&heights, 0, 40.0), 1);
    // Up past the card above's middle (54), not the one before it (18).
    assert_eq!(reorder_target(&heights, 2, 30.0), 2);
    assert_eq!(reorder_target(&heights, 2, -10.0), 1);
    // All the way down.
    assert_eq!(reorder_target(&heights, 0, 500.0), 3);
    assert_eq!(
        reordered(&[FxKind::Eq, FxKind::Comp, FxKind::Gate], 0, 2),
        vec![FxKind::Comp, FxKind::Gate, FxKind::Eq]
    );
}

// ------------------------------------------------------------ the sliders

#[test]
fn a_click_on_a_slider_sets_the_value_and_commits() {
    // The press sets the value; its release (a click) commits it.
    let fx = with(|fx| fx.comp_on = true);
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    let at = slider_at(&mut ui, "Threshold", 0.5);
    ui.point_at(at);
    let _ = ui.simulate([press(), release()]);
    let messages: Vec<_> = ui.into_messages().collect();
    let edits = track_edits(&messages);
    assert_eq!(edits.len(), 1);
    assert!((edits[0].comp.threshold_db - -24.0).abs() < 0.5);
    assert_eq!(messages.last(), Some(&Message::CommitFx));
    assert_eq!(commits(&messages), 1);
}

#[test]
fn a_held_slider_press_that_turns_into_a_pan_commits_once() {
    let fx = with(|fx| fx.comp_on = true);
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    // Left of the knob (at 3 : 1), which a press would hold instead.
    let at = slider_at(&mut ui, "Ratio", 0.05);
    drive(
        &mut ui,
        &[
            (at, press()),
            (
                Point::new(at.x + 30.0, at.y),
                move_to(Point::new(at.x + 30.0, at.y)),
            ),
            (
                Point::new(at.x + 40.0, at.y),
                move_to(Point::new(at.x + 40.0, at.y)),
            ),
        ],
    );
    // Mid-pan: live edits, no commit yet.
    ui.point_at(Point::new(at.x + 40.0, at.y));
    let _ = ui.simulate([release()]);
    let messages: Vec<_> = ui.into_messages().collect();
    let ratios: Vec<f64> = track_edits(&messages)
        .iter()
        .map(|f| f.comp.ratio)
        .collect();
    assert_eq!(ratios.len(), 3);
    assert!(ratios[2] > ratios[0], "it follows the pointer: {ratios:?}");
    assert_eq!(commits(&messages), 1);
    assert_eq!(messages.last(), Some(&Message::CommitFx));
}

#[test]
fn a_slider_drag_past_its_ends_clamps() {
    assert_eq!(fx_slider_value(-20.0, 154.0, -48.0, 0.0), -48.0);
    assert_eq!(fx_slider_value(400.0, 154.0, -48.0, 0.0), 0.0);
    assert!((fx_slider_value(77.0, 154.0, 1.0, 12.0) - 6.5).abs() < 1e-12);
}

/// The centre of the knob of the slider labelled `label` at `fraction`.
fn knob_at(ui: &mut iced_test::Simulator<'_, Message>, label: &str, fraction: f32) -> Point {
    let left = slider_at(ui, label, 0.0);
    let right = slider_at(ui, label, 1.0);
    let x = thin_slider_knob_x(fraction, right.x - left.x, KNOB);
    Point::new(left.x + x, left.y)
}

#[test]
fn an_fx_slider_reads_the_value_its_knob_is_drawn_at() {
    // Read over the full width, a press on the knob's centre moved it
    // anywhere but mid-travel.
    let width = 103.0;
    for t in [0.0, 0.25, 0.7, 1.0] {
        let v = fx_slider_value(thin_slider_knob_x(t, width, KNOB), width, -48.0, 0.0);
        assert!((v - (-48.0 + 48.0 * f64::from(t))).abs() < 1e-4, "{t}: {v}");
    }
}

// In a scrolled inspector the threshold moved from the first pixel, and a
// double click that wobbled reset nothing.
#[test]
fn a_scrolled_panel_answers_as_at_rest() {
    let fx = with(|fx| {
        fx.eq_on = true;
        fx.eq[2].gain_db = 6.0;
        fx.comp_on = true;
        fx.comp.threshold_db = -34.0;
    });
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    let well = eq_box(&mut ui);
    let presses = [
        knob_at(&mut ui, "Threshold", 14.0 / 48.0),
        slider_at(&mut ui, "Ratio", 0.5),
        Point::new(well.center_x(), well.y + 30.0),
    ];
    // As tall as what is pressed.
    let size = Size::new(W, 600.0);
    assert_same_when_scrolled(size, &presses, || track(Some(&fx)).view());
}

// It did nothing for a click's 4 px and then jumped by them, from -34 to
// -31.4 dB: 1 dB up took going past it and back.
#[test]
fn a_slow_drag_of_the_threshold_goes_on_from_where_it_stands() {
    let fx = with(|fx| {
        fx.comp_on = true;
        fx.comp.threshold_db = -34.0;
    });
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    let knob = knob_at(&mut ui, "Threshold", 14.0 / 48.0);
    let width = slider_at(&mut ui, "Threshold", 1.0).x - slider_at(&mut ui, "Threshold", 0.0).x;
    let across = iced::Vector::new(1.0, 0.0);
    assert_goes_on(-34.0, across, 48.0 / f64::from(width - KNOB), 30, |path| {
        let edits = dragged(&fx, knob, path);
        edits.iter().map(|fx| fx.comp.threshold_db).collect()
    });
}

// A press 3 px either side of the Threshold knob's centre jumped the value
// (-34 -> -31 -> -34 dB), and a double click set -33 dB.
#[test]
fn a_press_on_an_fx_sliders_knob_holds_it_and_a_double_click_resets_it() {
    use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick};
    let fx = with(|fx| {
        fx.comp_on = true;
        fx.comp.threshold_db = -34.0;
    });
    let fraction = 14.0 / 48.0;
    for dx in [3.0, -3.0, 0.0] {
        let mut ui = simulator(SIZE, view(track(Some(&fx))));
        let knob = knob_at(&mut ui, "Threshold", fraction);
        ui.point_at(Point::new(knob.x + dx, knob.y));
        let _ = ui.simulate([press(), release()]);
        assert!(ui.into_messages().next().is_none(), "{dx}: a click holds");
    }
    // A drag from it moves the value by the pointer's travel alone, past a
    // click's 4 px.
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    let knob = knob_at(&mut ui, "Threshold", fraction);
    let width = slider_at(&mut ui, "Threshold", 1.0).x - slider_at(&mut ui, "Threshold", 0.0).x;
    let grabbed = Point::new(knob.x + 3.0, knob.y);
    let to = Point::new(grabbed.x + 14.0, grabbed.y);
    drive(&mut ui, &[(grabbed, press()), (to, move_to(to))]);
    ui.point_at(to);
    let _ = ui.simulate([release()]);
    let messages: Vec<_> = ui.into_messages().collect();
    let edits = track_edits(&messages);
    assert_eq!(edits.len(), 1);
    let expected = -34.0 + 48.0 * 10.0 / f64::from(width - KNOB);
    assert!(
        (edits[0].comp.threshold_db - expected).abs() < 1e-3,
        "{}",
        edits[0].comp.threshold_db
    );
    assert_eq!(commits(&messages), 1);
    // A double click: the compressor's default.
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    let knob = knob_at(&mut ui, "Threshold", fraction);
    ui.point_at(knob);
    // Handled at one tick of the clock the slider times clicks by.
    let double = [press(), release(), press(), release()];
    let _ = handled_at(tick(), || ui.simulate(double));
    let messages: Vec<_> = ui.into_messages().collect();
    let edits = track_edits(&messages);
    assert_eq!(edits.len(), 1);
    assert_eq!(
        edits[0].comp.threshold_db,
        CompSettings::DEFAULT.threshold_db
    );
    assert_eq!(commits(&messages), 1);
    // Two clicks 10 px apart are two values, and a click then a drag of the
    // knob is that drag.
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    let double_at = |ui: &mut iced_test::Simulator<'_, Message>, from: Point, to: Point| {
        ui.point_at(from);
        let _ = handled_at(tick(), || ui.simulate([press(), release()]));
        ui.point_at(to);
        let _ = handled_at(tick(), || ui.simulate([press(), release()]));
    };
    let off = Point::new(knob.x + 30.0, knob.y);
    double_at(&mut ui, off, Point::new(off.x + 10.0, off.y));
    let messages: Vec<_> = ui.into_messages().collect();
    let edits = track_edits(&messages);
    assert_eq!(edits.len(), 2, "{messages:?}");
    let apart = edits[1].comp.threshold_db - edits[0].comp.threshold_db;
    let px = 48.0 / f64::from(width - KNOB);
    assert!((apart - 10.0 * px).abs() < 1e-3, "{apart}");
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    ui.point_at(knob);
    let _ = handled_at(tick(), || ui.simulate([press(), release()]));
    let to = Point::new(knob.x + 14.0, knob.y);
    let _ = handled_at(tick(), || {
        hand_in(&mut ui, [press(), move_to(to), release()])
    });
    let messages: Vec<_> = ui.into_messages().collect();
    let edits = track_edits(&messages);
    assert_eq!(edits.len(), 1, "{messages:?}");
    assert!((edits[0].comp.threshold_db - expected).abs() < 1e-3);
    assert_eq!(commits(&messages), 1);
}

#[test]
fn a_double_click_on_an_effects_mix_sets_the_mix_it_is_switched_on_with() {
    use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick};
    // The module's stored default Mix is 0 %, silence for an effect that
    // is on.
    let fx = with(|fx| {
        fx.delay_on = true;
        fx.delay.mix = 0.6;
    });
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    let knob = knob_at(&mut ui, "Mix", 0.6);
    ui.point_at(knob);
    let double = [press(), release(), press(), release()];
    let _ = handled_at(tick(), || ui.simulate(double));
    let edits = track_edits(&ui.into_messages().collect::<Vec<_>>());
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].delay.mix, AUDIBLE_DELAY_MIX);
}

#[test]
fn a_two_finger_trackpad_swipe_over_the_editors_moves_nothing() {
    // The swipe scrolls the panel; it must not also move (and save) the
    // slider or EQ band it crosses.
    let fx = with(|fx| {
        fx.comp_on = true;
        fx.eq_on = true;
    });
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    let slider = slider_at(&mut ui, "Threshold", 0.5);
    let graph = eq_box(&mut ui).center();
    for at in [slider, graph] {
        ui.point_at(at);
        let swipe = pan_zoom::swipe(&[(30.0, -20.0), (60.0, -40.0)], Instant::now());
        pan_zoom::simulate(&mut ui, swipe);
    }
    assert!(ui.into_messages().next().is_none());
}

// A scroll down the inspector stopped where it brought the EQ under the
// pointer, and its next notches widened or narrowed a band, unasked.
#[test]
fn a_scroll_that_reaches_the_eq_goes_on_and_changes_no_band() {
    use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick};
    let fx = with(|fx| {
        fx.eq_on = true;
        fx.comp_on = true;
        fx.order = reordered(&fx.order, 0, 3);
    });
    const HEIGHT: f32 = 300.0;
    let panel = container(track(Some(&fx)).view()).width(W).height(HEIGHT);
    let mut ui = simulator(Size::new(W, HEIGHT), panel);
    let well = eq_box(&mut ui);
    let at = Point::new(well.center_x(), 150.0);
    assert!(well.y > at.y + 40.0, "below the pointer: {well:?}");
    ui.point_at(at);
    // To where a 40 px notch more takes the well's top past the pointer.
    let notches = ((well.y - at.y) / 40.0).ceil();
    for _ in 0..notches as usize + 1 {
        let _ = handled_at(tick(), || ui.simulate([wheel(0.0, -1.0)]));
    }
    let top = well.y - 40.0 * (notches + 1.0);
    assert!((at.y - 80.0..at.y - 40.0).contains(&top), "{top}");
    // One the other way that begins on it is its own: on the first px it has
    // here, so no notch stopped short.
    ui.point_at(Point::new(at.x, top + 1.0));
    let _ = handled_at(tick(), || ui.simulate([wheel(0.0, 1.0)]));
    let messages: Vec<_> = ui.into_messages().collect();
    let edits = track_edits(&messages);
    assert_eq!(messages.len(), 1, "the last notch's alone: {messages:?}");
    let i = nearest_band(&fx.eq, f64::from(at.x - well.x), f64::from(well.width));
    let mut narrowed = fx.clone();
    narrowed.eq[i].q = q_after_wheel(fx.eq[i].q, -40.0);
    assert_eq!(edits, [narrowed]);
}

#[test]
fn a_wheel_over_the_eq_sets_the_nearest_bands_q_and_a_precise_one_too() {
    // `onPointerSignal`: a scroll signal, a mouse wheel's (40 px a line)
    // or a precise device's without gesture phases (its points).
    let fx = with(|fx| fx.eq_on = true);
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    let graph = eq_box(&mut ui).center();
    ui.point_at(graph);
    let mut pad = pan_zoom::Trackpad::new();
    let t = Instant::now();
    pan_zoom::simulate(&mut ui, [pad.lines(0.0, 1.0, t), pad.pixels(0.0, -40.0, t)]);
    let messages: Vec<_> = ui.into_messages().collect();
    assert_eq!(messages.len(), 2, "{messages:?}");
}

// ------------------------------------------------------------------- EQ

#[test]
fn an_eq_band_drag_edits_live_and_commits_on_release() {
    let fx = with(|fx| fx.eq_on = true);
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    let b = eq_box(&mut ui);
    let c = b.center();
    // In one movement, 50 px, as a quick drag is: it moved nothing, and
    // where there were more, they moved the band the first had got to.
    let to = Point::new(c.x + 40.0, c.y - 30.0);
    drive(&mut ui, &drag_steps(c, &[to]));
    let messages: Vec<_> = ui.into_messages().collect();
    let edits = track_edits(&messages);
    assert_eq!(edits.len(), 1);
    // The band nearest the press (x = 117 of 235: the 700 Hz peak), its dot
    // moved as the pointer was past a click's 4 px, 46 px of the 50: freq
    // from x, gain from y.
    let (w, h) = (f64::from(b.width), plot_height(f64::from(EQ_HEIGHT)));
    let dot = band_dot(&fx.eq[2], w, h);
    let band = edits[0].eq[2];
    assert!(band.enabled);
    let freq = x_to_freq(dot.x + 40.0 * 0.92, w);
    assert!((band.freq - freq).abs() < 0.01, "{band:?} vs {freq}");
    let gain = y_to_db(dot.y - 30.0 * 0.92, h);
    assert!((band.gain_db - gain).abs() < 1e-4, "{band:?} vs {gain}");
    assert!(band.gain_db > 0.0);
    assert!(edits[0].eq_on);
    assert_eq!(messages.last(), Some(&Message::CommitFx));
    assert_eq!(commits(&messages), 1);
}

/// The edits a drag from `at` along `path` makes to `fx`.
fn dragged(fx: &TrackFx, at: Point, path: &[iced::Vector]) -> Vec<TrackFx> {
    let mut ui = simulator(SIZE, view(track(Some(fx))));
    let path: Vec<_> = path.iter().map(|&by| at + by).collect();
    drive(&mut ui, &drag_steps(at, &path));
    track_edits(&ui.into_messages().collect::<Vec<_>>())
}

// A band went to the pointer, however far above or below its dot it was
// pressed: from 12 px under it, a drag straight across cut it by 4.8 dB. And a
// slow drag jumped by a click's 4 px as it began.
#[test]
fn a_band_is_held_where_it_was_taken_and_goes_on_from_there() {
    let (across, up) = (iced::Vector::new(1.0, 0.0), iced::Vector::new(0.0, -1.0));
    for gain_db in [0.0, 3.0, -4.0] {
        // The 700 Hz peak, taken on its dot, and well above, below and beside
        // it.
        let fx = with(|fx| {
            fx.eq_on = true;
            fx.eq[2].gain_db = gain_db;
        });
        let mut ui = simulator(SIZE, view(track(Some(&fx))));
        let b = eq_box(&mut ui);
        let (w, h) = (f64::from(b.width), plot_height(f64::from(EQ_HEIGHT)));
        let dot = band_dot(&fx.eq[2], w, h);
        for (dx, dy) in [(0.0, 0.0), (3.0, 12.0), (-8.0, -20.0)] {
            let at = Point::new(b.x + dot.x as f32 + dx, b.y + dot.y as f32 + dy);
            let per_px = y_to_db(dot.y - 1.0, h) - gain_db;
            assert_goes_on(gain_db, up, per_px, 25, |path| {
                let edits = dragged(&fx, at, path);
                for fx in &edits {
                    assert!((fx.eq[2].freq - 700.0).abs() < 1e-3, "{:?}", fx.eq[2]);
                }
                edits.iter().map(|fx| fx.eq[2].gain_db).collect()
            });
            assert_goes_on(dot.x, across, 1.0, 100, |path| {
                let edits = dragged(&fx, at, path);
                for fx in &edits {
                    assert!((fx.eq[2].gain_db - gain_db).abs() < 1e-3, "{:?}", fx.eq[2]);
                }
                edits.iter().map(|fx| freq_to_x(fx.eq[2].freq, w)).collect()
            });
        }
    }
}

// Every other control goes back to its default on a double click; on a band
// it did nothing.
#[test]
fn a_double_click_on_an_eq_band_puts_its_gain_back() {
    use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick, unhurried_tick};
    let fx = with(|fx| {
        fx.eq_on = true;
        fx.eq[1].gain_db = 6.0;
        fx.eq[2] = EqBand {
            freq: 900.0,
            gain_db: -4.0,
            q: 2.5,
            ..fx.eq[2]
        };
    });
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    let b = eq_box(&mut ui);
    let (w, h) = (f64::from(b.width), plot_height(f64::from(EQ_HEIGHT)));
    let dot = band_dot(&fx.eq[2], w, h);
    let at = Point::new(b.x + dot.x as f32 + 2.0, b.y + dot.y as f32 - 3.0);
    let clicks = |second: Point| {
        let mut ui = simulator(SIZE, view(track(Some(&fx))));
        ui.point_at(at);
        let _ = handled_at(tick(), || ui.simulate([press(), release()]));
        ui.point_at(second);
        let _ = handled_at(unhurried_tick(), || ui.simulate([press(), release()]));
        ui.into_messages().collect::<Vec<_>>()
    };
    // The nearest band's gain alone, saved.
    let messages = clicks(at);
    let mut reset = fx.clone();
    reset.eq[2].gain_db = 0.0;
    assert_eq!(track_edits(&messages), [reset]);
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert_eq!(messages.last(), Some(&Message::CommitFx));
    // Two clicks apart are no double click.
    assert_eq!(clicks(Point::new(at.x + 10.0, at.y)), []);
    // Its tooltip says so, as every other's does.
    use crate::ui::core::widgets::material_tooltip::testing::tip_reads;
    assert!(EQ_TIP.ends_with("Double-click it to reset its gain"));
    let tip = format!("{EQ_TIP}\n{EQ_KEYS_HINT}");
    assert!(tip_reads(SIZE, at, view(track(Some(&fx))), &tip));
}

/// The EQ's well at `fx`, where band `i`'s dot is drawn, and the panel at
/// rest and with a press held on that dot and dragged, the band not moved
/// for it.
fn band_held(fx: &TrackFx, i: usize) -> (Rectangle, Point, [anim::Frames; 2]) {
    let well = eq_box(&mut simulator(SIZE, view(track(Some(fx)))));
    let plot = plot_height(f64::from(EQ_HEIGHT));
    let dot = band_dot(&fx.eq[i], f64::from(well.width), plot);
    let x = (dot.x as f32).clamp(DOT_ROOM, well.width - DOT_ROOM);
    let at = Point::new(well.x + x, well.y + dot.y as f32);
    let start = Instant::now();
    let windows = [false, true].map(|held| {
        let mut window = anim::Frames::new(SIZE);
        window.point_at(at);
        window.frame(view(track(Some(fx))), &[], start);
        if held {
            window.frame(view(track(Some(fx))), &[press()], start + anim::MS);
            window.point_at(at + iced::Vector::new(0.0, 5.0));
            window.frame(view(track(Some(fx))), &[], start + 2 * anim::MS);
        }
        window
    });
    (well, at, windows)
}

// Its reading was drawn over the band being dragged: 20 to 250 Hz, 4 to 14 dB
// up. And a band all the way up was cut in half by the well's top.
#[test]
fn a_bands_reading_keeps_off_the_band_and_its_dot_is_whole() {
    let node = Studio::TEXT_PRIMARY;
    for (freq, gain_db) in [
        (20.0, 9.0),
        (60.0, 9.0),
        (250.0, 15.0),
        (595.0, 12.0),
        (605.0, 12.0),
        (18000.0, 15.0),
    ] {
        let case = format!("{freq} Hz, {gain_db} dB");
        let fx = with(|fx| {
            fx.eq_on = true;
            fx.eq[3].freq = freq;
            fx.eq[3].gain_db = gain_db;
        });
        let (well, dot, [still, held]) = band_held(&fx, 3);
        for (dx, dy) in [(0.0, 0.0), (0.0, -1.5), (0.0, 1.0), (-1.5, 0.0), (1.0, 0.0)] {
            let at = Point::new(dot.x + dx, dot.y + dy);
            assert!(anim::near(held.pixel(at), node), "{case}: {at:?}");
        }
        // Inside the well's outline, its ring too.
        assert!(dot.y - 4.25 >= well.y + 1.0, "{case}");
        // What the reading covers.
        let covered: Vec<Point> = (well.y as usize + 1..(well.y + well.height) as usize)
            .flat_map(|y| {
                (well.x as usize..(well.x + well.width) as usize)
                    .map(move |x| Point::new(x as f32, y as f32))
            })
            .filter(|&p| still.pixel(p) != held.pixel(p))
            .collect();
        assert!(covered.len() > 500, "{case}: a reading is shown");
        let nearest = covered
            .iter()
            .map(|p| (p.x - dot.x).abs())
            .fold(f32::MAX, f32::min);
        assert!(nearest > 4.25, "{case}: {nearest} px off");
    }
}

// Taken for a drag, a click near the top with 3 px of wobble put the nearest
// band 10 dB up, and saved it.
#[test]
fn a_click_on_the_eq_that_wobbles_moves_no_band() {
    let fx = with(|fx| fx.eq_on = true);
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    let b = eq_box(&mut ui);
    let at = Point::new(b.center_x(), b.y + 10.0);
    let by = |dx: f32, dy: f32| Point::new(at.x + dx, at.y + dy);
    drive(
        &mut ui,
        &drag_steps(
            at,
            &[by(3.0, 0.0), by(0.0, 0.0), by(0.0, 3.0), by(1.0, 1.0)],
        ),
    );
    let messages: Vec<_> = ui.into_messages().collect();
    assert!(messages.is_empty(), "{messages:?}");
}

#[test]
fn a_wheel_q_edit_is_live_at_once_and_commits_after_its_debounce() {
    let fx = with(|fx| fx.eq_on = true);
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    let at = eq_box(&mut ui).center();
    ui.point_at(at);
    let start = Instant::now();
    let _ = ui.simulate([wheel(0.0, 1.0)]);
    // Within the debounce: the edit is live, not yet written.
    let _ = ui.simulate([redraw(start)]);
    let _ = ui.simulate([redraw(start + Duration::from_millis(200))]);
    let _ = ui.simulate([redraw(Instant::now() + Duration::from_millis(500))]);
    let _ = ui.simulate([redraw(Instant::now() + Duration::from_millis(1500))]);
    let messages: Vec<_> = ui.into_messages().collect();
    let edits = track_edits(&messages);
    assert_eq!(edits.len(), 1);
    // The 700 Hz peak (nearest the middle), narrowed: scrolling up raised
    // its Q.
    let band = edits[0].eq[2];
    assert!((band.q - q_after_wheel(1.0, -40.0)).abs() < 1e-12);
    assert!(band.q > 1.0);
    assert!(edits[0].eq_on);
    // Written once, after the debounce.
    assert_eq!(messages.last(), Some(&Message::CommitFx));
    assert_eq!(commits(&messages), 1);
}

#[test]
fn the_q_wheel_clamps_and_follows_the_scroll_direction() {
    assert!(q_after_wheel(1.0, -40.0) > 1.0);
    assert!(q_after_wheel(1.0, 40.0) < 1.0);
    assert_eq!(q_after_wheel(13.9, -4000.0), 14.0);
    assert_eq!(q_after_wheel(0.31, 4000.0), 0.3);
}

#[test]
fn the_eq_curve_mirrors_the_engines_biquads() {
    // A peaking band reads its gain at its own frequency, and nothing far
    // from it.
    let peak = EqBand {
        gain_db: 6.0,
        ..EqBand::new(vocara_model::models::audio_fx::EqBandKind::Peaking, 1000.0)
    };
    assert!((band_db(&peak, 1000.0) - 6.0).abs() < 1e-6);
    assert!(band_db(&peak, 30.0).abs() < 0.1);
    // Off, or flat, it is silent.
    assert_eq!(
        band_db(
            &EqBand {
                enabled: false,
                ..peak
            },
            1000.0
        ),
        0.0
    );
    assert_eq!(
        band_db(
            &EqBand {
                gain_db: 0.0,
                ..peak
            },
            1000.0
        ),
        0.0
    );
    // Shelves reach their gain beyond their corner.
    let low = EqBand {
        gain_db: -9.0,
        ..EqBand::with_q(
            vocara_model::models::audio_fx::EqBandKind::LowShelf,
            100.0,
            0.7,
        )
    };
    assert!((band_db(&low, 20.0) - -9.0).abs() < 0.3);
    assert!(band_db(&low, 10000.0).abs() < 0.1);
    let high = EqBand {
        gain_db: 4.0,
        ..EqBand::with_q(
            vocara_model::models::audio_fx::EqBandKind::HighShelf,
            6000.0,
            0.7,
        )
    };
    assert!((band_db(&high, 20000.0) - 4.0).abs() < 0.3);
    // The EQ sums its bands, and an EQ that is off is flat.
    let bands = [peak, high];
    let sum = total_db(&bands, true, 1000.0);
    assert!((sum - band_db(&peak, 1000.0) - band_db(&high, 1000.0)).abs() < 1e-12);
    assert_eq!(total_db(&bands, false, 1000.0), 0.0);
    // The memoized response is that sum at the render points.
    let r = response_of(&bands);
    assert_eq!(r.len(), SPECTRUM_POINTS);
    assert_eq!(r[10], total_db(&bands, true, spectrum_point_freq(10)));
}

#[test]
fn the_graph_maps_log_frequency_and_db() {
    assert_eq!(freq_to_x(20.0, 300.0), 0.0);
    assert!((freq_to_x(18000.0, 300.0) - 300.0).abs() < 1e-9);
    assert!((x_to_freq(freq_to_x(1234.0, 300.0), 300.0) - 1234.0).abs() < 1e-6);
    // Past the box, the frequency holds at its ends.
    assert_eq!(x_to_freq(-10.0, 300.0), 20.0);
    assert!((x_to_freq(400.0, 300.0) - 18000.0).abs() < 1e-6);
    // The gain's scale starts a dot's room under the top.
    let top = f64::from(DOT_ROOM);
    assert_eq!(db_to_y(0.0, 120.0), (top + 120.0) / 2.0);
    assert_eq!(db_to_y(15.0, 120.0), top);
    assert_eq!(db_to_y(-15.0, 120.0), 120.0);
    assert_eq!(y_to_db(top, 120.0), 15.0);
    assert_eq!(y_to_db(120.0, 120.0), -15.0);
    assert_eq!(y_to_db(-50.0, 120.0), 15.0);
    // A drag keeps the band inside the engine's range and turns it on.
    let off = EqBand {
        enabled: false,
        ..EqBand::new(vocara_model::models::audio_fx::EqBandKind::Peaking, 500.0)
    };
    let y = db_to_y(7.5, plot_height(f64::from(EQ_HEIGHT)));
    let moved = band_dragged_to(&off, 600.0, y, 300.0);
    assert!(moved.enabled);
    assert!((moved.freq - 18000.0).abs() < 1e-6);
    assert!((moved.gain_db - 7.5).abs() < 1e-12);
}

// The Telephone preset's high- and low-pass nodes sat on the axis labels,
// which read "1●0" and "1●k", and its curve ran through "20": a band cut
// all the way down keeps above the labels.
#[test]
fn a_band_cut_all_the_way_down_keeps_above_the_axis_labels() {
    use vocara_model::models::audio_fx::EqBandKind;
    // Where the labels' glyphs start: 9 px text whose line ends 3 px above
    // the well's bottom.
    let labels_top = EQ_HEIGHT - 3.0 - 9.0;
    // A node: a 3.5 px disc in a 1.5 px ring.
    let floor = db_to_y(-EQ_MAX_DB, plot_height(f64::from(EQ_HEIGHT))) as f32;
    assert!(floor + 3.5 + 0.75 < labels_top, "{floor}");
    let cut = [EqBand {
        gain_db: -EQ_MAX_DB,
        ..EqBand::new(EqBandKind::Peaking, 1000.0)
    }];
    let lowest = curve_points(&cut, true, Size::new(268.0, EQ_HEIGHT))
        .iter()
        .map(|p| p.y)
        .fold(0.0f32, f32::max);
    assert!(lowest + 0.75 < labels_top, "{lowest}");
    // And a drag to the bottom of the scale is the full cut.
    let dragged = band_dragged_to(&cut[0], 100.0, f64::from(floor), 268.0);
    assert!((dragged.gain_db + EQ_MAX_DB).abs() < 1e-9);
}

// The live spectrum ran down the well's full height, over the axis labels:
// loud round 1 kHz (the Telephone preset's band), it covered "1k". It
// stands on the labels' strip, as the curve and the nodes do.
#[test]
fn the_spectrum_keeps_above_the_axis_labels() {
    let labels_top = EQ_HEIGHT - 3.0 - 9.0;
    let h = f64::from(EQ_HEIGHT);
    let floor = spectrum_y(-200.0, -30.0, h);
    assert_eq!(floor, plot_height(h) as f32, "silence: the floor");
    assert!(floor < labels_top, "{floor} above {labels_top}");
    // The loudest, near the top; the ceiling higher still is no lower.
    let loudest = spectrum_y(-30.0, -30.0, h);
    assert!(loudest < floor && loudest > 0.0, "{loudest}");
    assert!(spectrum_y(0.0, -30.0, h) == loudest);
}

// The same, on what the panel draws: a loud take's spectrum fills the plot
// and leaves the labels' strip as it is with no spectrum at all. (The test
// above checks only the mapping: a fill or clip run down the well's full
// height again would have passed it.)
#[test]
fn a_loud_spectrum_drawn_leaves_the_axis_labels_strip_as_it_was() {
    fn panel<'a>(fx: &'a TrackFx, col: Option<&'a [f32]>) -> FxPanel<'a> {
        FxPanel {
            eq_input: col.map(|col| EqInput {
                col,
                bin_hz: BIN_HZ,
            }),
            ..track(Some(fx))
        }
    }
    let fx = with(|fx| fx.eq_on = true);
    let loud = column(|_| -6.0);
    let well = eq_box(&mut simulator(SIZE, view(panel(&fx, None))));
    // Drawn until the analyzer settles.
    let drawn = |col: Option<&[f32]>| {
        let mut window = anim::Frames::new(SIZE);
        let mut t = Instant::now();
        for _ in 0..600 {
            if !window.frame(view(panel(&fx, col)), &[], t) {
                break;
            }
            t += 16 * anim::MS;
        }
        window
    };
    let (blank, lit) = (drawn(None), drawn(Some(&loud)));
    let plot = plot_height(f64::from(EQ_HEIGHT)) as f32;
    let low = Point::new(well.center_x(), well.y + 0.8 * plot);
    assert_ne!(lit.pixel(low), blank.pixel(low), "the plot, filled");
    let strip = (well.y + plot + 2.0) as usize..(well.y + EQ_HEIGHT - 1.0) as usize;
    assert!(!strip.is_empty());
    for y in strip {
        for x in (well.x + 2.0) as usize..(well.x + well.width - 2.0) as usize {
            let at = Point::new(x as f32, y as f32);
            assert_eq!(lit.pixel(at), blank.pixel(at), "{at:?}");
        }
    }
}

#[test]
fn the_nearest_band_is_the_closest_handle_column() {
    let bands = vocara_model::models::audio_fx::FLAT_BANDS;
    let w = 268.0;
    assert_eq!(nearest_band(&bands, 0.0, w), 0);
    assert_eq!(nearest_band(&bands, freq_to_x(700.0, w) + 3.0, w), 2);
    assert_eq!(nearest_band(&bands, w, w), 5);
}

#[test]
fn the_readout_pill_reads_frequency_and_signed_gain() {
    let band = |freq, gain_db| EqBand {
        gain_db,
        ..EqBand::new(vocara_model::models::audio_fx::EqBandKind::Peaking, freq)
    };
    assert_eq!(
        readout_pill_text(&band(250.4, 3.25), false),
        "250 Hz  ·  +3.3 dB"
    );
    assert_eq!(
        readout_pill_text(&band(2500.0, -6.0), false),
        "2.5 kHz  ·  −6.0 dB"
    );
    // Just under zero it read "−0.0 dB"; zero is "0.0" either side.
    assert_eq!(
        readout_pill_text(&band(250.0, -0.04), false),
        "250 Hz  ·  0.0 dB"
    );
    assert_eq!(
        readout_pill_text(&band(250.0, 0.0), false),
        "250 Hz  ·  0.0 dB"
    );
    assert_eq!(fmt_hz(999.6), "1000 Hz");
    let band = EqBand {
        q: 2f64.powf(0.25),
        ..band(250.0, 0.0)
    };
    assert_eq!(
        readout_pill_text(&band, true),
        "250 Hz  ·  0.0 dB  ·  Q 1.19"
    );
}

// -------------------------------------------------------------- analyzer

/// A real input column: 1025 bins at 48 kHz / 2048.
fn column(db: impl Fn(usize) -> f32) -> Vec<f32> {
    (0..1025).map(db).collect()
}

const BIN_HZ: f64 = 48000.0 / 2048.0;

/// Ticks `data` every 16 ms from `t` until a frame changes nothing (at
/// most `cap` frames): how many frames it ran, and the time after.
fn settle(
    data: &mut SpectrumData,
    ticker: &mut SpectrumTicker,
    input: Option<EqInput<'_>>,
    mut t: Instant,
    cap: usize,
) -> (usize, Instant) {
    let mut frames = 0;
    while frames < cap {
        let dt = ticker.frame(t);
        frames += 1;
        t += Duration::from_millis(16);
        if !spectrum_tick(data, input, dt) && dt > 0.0 {
            ticker.stop();
            break;
        }
    }
    (frames, t)
}

#[test]
fn the_eq_analyzer_stops_ticking_once_settled_and_a_new_input_wakes_it() {
    let col = column(|b| -40.0 - (b % 7) as f32);
    let input = Some(EqInput {
        col: &col,
        bin_hz: BIN_HZ,
    });
    let mut data = SpectrumData::default();
    let mut ticker = SpectrumTicker::default();
    let (frames, t) = settle(&mut data, &mut ticker, input, Instant::now(), 600);
    assert!(frames < 600, "settled");
    assert!(!ticker.running(), "idle");
    assert!(data.has_signal);

    // Woken with nothing new (an unrelated rebuild): one frame, settled.
    let (again, t) = settle(
        &mut data,
        &mut ticker,
        input,
        t + Duration::from_secs(1),
        600,
    );
    assert_eq!(again, 1);

    // The playhead moved onto louder input: it runs again, then idles.
    let louder = column(|b| -20.0 - (b % 5) as f32);
    let moved = Some(EqInput {
        col: &louder,
        bin_hz: BIN_HZ,
    });
    let (frames, _) = settle(&mut data, &mut ticker, moved, t, 600);
    assert!(frames > 1);
    assert!(frames < 600);
}

#[test]
fn an_input_spectrum_arriving_while_the_analyzer_idles_shows() {
    // Idle and blank (no input yet): a computed column arrives.
    let mut data = SpectrumData::default();
    let mut ticker = SpectrumTicker::default();
    let (_, t) = settle(&mut data, &mut ticker, None, Instant::now(), 600);
    assert!(!data.has_signal, "an idle EQ stays blank");
    let col = column(|_| -20.0);
    let dt = ticker.frame(t);
    assert!(spectrum_tick(
        &mut data,
        Some(EqInput {
            col: &col,
            bin_hz: BIN_HZ
        }),
        dt
    ));
    assert!(data.has_signal);
}

#[test]
fn the_eq_analyzer_decays_to_the_floor_before_it_idles() {
    let col = column(|_| -10.0);
    let input = Some(EqInput {
        col: &col,
        bin_hz: BIN_HZ,
    });
    let mut data = SpectrumData::default();
    let mut ticker = SpectrumTicker::default();
    let mut t = Instant::now();
    for _ in 0..2 {
        let dt = ticker.frame(t);
        spectrum_tick(&mut data, input, dt);
        t += Duration::from_millis(16);
    }
    let ceil = data.ceil;
    // The input goes away (the playhead left the clip): the release takes a
    // few seconds at 34 dB/s, and the ticker runs all of it.
    let (frames, _) = settle(&mut data, &mut ticker, None, t, 1000);
    assert!(frames > 100, "the full release is animated ({frames})");
    assert!(frames < 1000);
    assert!(data.pre.iter().all(|&p| p == -200.0), "at the floor");
    assert_eq!(data.ceil, ceil, "the scale holds without input");
}

/// Its scale follows the loudest there is, down to silence: in a pause of a
/// take, or a gap between two clips, the graph filled up from the bottom.
#[test]
fn the_eq_analyzer_shows_nothing_of_a_silence() {
    fn input(col: &[f32]) -> Option<EqInput<'_>> {
        let bin_hz = BIN_HZ;
        Some(EqInput { col, bin_hz })
    }
    let h = f64::from(EQ_HEIGHT);
    let height = |data: &SpectrumData| {
        let tops = data
            .pre
            .iter()
            .map(|&db| spectrum_y(f64::from(db), data.ceil, h));
        spectrum_y(-200.0, 0.0, h) - tops.fold(f32::INFINITY, f32::min)
    };
    let mut data = SpectrumData::default();
    spectrum_tick(&mut data, input(&column(|_| -180.0)), 0.016);
    assert!(!data.has_signal, "blank until there is something");

    // Quiet for a minute, which brings the scale down, then silent.
    for (level, shown) in [(-45.0, true), (-180.0, false)] {
        let col = column(|_| level);
        for _ in 0..60 * 60 {
            spectrum_tick(&mut data, input(&col), 1.0 / 60.0);
        }
        let height = height(&data);
        assert_eq!(height > 0.0, shown, "{height} px at {level} dB");
    }
}

#[test]
fn the_ticker_counts_its_frames_like_a_restarted_flutter_ticker() {
    let mut ticker = SpectrumTicker::default();
    let t = Instant::now();
    // A (re)started ticker's first frames count 16 ms.
    assert_eq!(ticker.frame(t), 0.016);
    assert_eq!(ticker.frame(t + Duration::from_millis(20)), 0.016);
    assert!((ticker.frame(t + Duration::from_millis(45)) - 0.025).abs() < 1e-9);
    // A long gap counts at most 0.1 s.
    assert_eq!(ticker.frame(t + Duration::from_secs(3)), 0.1);
    ticker.stop();
    assert!(!ticker.running());
    assert_eq!(ticker.frame(t + Duration::from_secs(9)), 0.016);
    assert!(ticker.running());
}

#[test]
fn the_analyzer_asks_for_frames_only_while_it_moves() {
    // The EQ analyzer ticked at the display rate for as long as it was on
    // screen; a paused transport never let the app go idle.
    let fx = with(|fx| fx.eq_on = true);
    let col = column(|b| -40.0 - (b % 7) as f32);
    fn panel<'a>(fx: &'a TrackFx, col: &'a [f32]) -> FxPanel<'a> {
        FxPanel {
            eq_input: Some(EqInput {
                col,
                bin_hz: BIN_HZ,
            }),
            ..track(Some(fx))
        }
    }
    let mut frames = Frames::new(SIZE);
    let mut t = Instant::now();
    let mut n = 0;
    loop {
        let frame = frames.run(view(panel(&fx, &col)), Point::ORIGIN, &[redraw(t)]);
        n += 1;
        t += Duration::from_millis(16);
        if frame.redraw == window::RedrawRequest::Wait || n >= 600 {
            break;
        }
        assert_eq!(frame.redraw, window::RedrawRequest::NextFrame);
    }
    assert!(n < 600, "it settles and stops asking");

    // The playhead moved: a new column wakes it.
    let moved = column(|b| -25.0 - (b % 3) as f32);
    let frame = frames.run(view(panel(&fx, &moved)), Point::ORIGIN, &[redraw(t)]);
    assert_eq!(frame.redraw, window::RedrawRequest::NextFrame);
}

#[test]
fn the_analyzer_draws_a_takes_input_never_a_buss() {
    let col = column(|_| -30.0);
    let input = Some(EqInput {
        col: &col,
        bin_hz: BIN_HZ,
    });
    let fx = TrackFx::flat();
    let take = FxPanel {
        eq_input: input,
        ..track(Some(&fx))
    };
    assert!(take.analyzer_input().is_some(), "a take has a pre-EQ input");
    let routed = FxPanel {
        eq_input: input,
        ..bus(&fx)
    };
    assert!(
        routed.analyzer_input().is_none(),
        "a bus is a sum of routed takes — it has no input column"
    );
}

// -------------------------------------------------------------- GR meter

#[test]
fn the_gain_reduction_meter_shows_the_reading_it_is_given() {
    let fx = with(|fx| fx.comp_on = true);
    let mut ui = simulator(
        SIZE,
        view(FxPanel {
            gain_reduction_db: 6.0,
            ..bus(&fx)
        }),
    );
    assert!(text_at(&mut ui, &gr_badge(6.0), 0).is_some());
}

#[test]
fn the_gain_reduction_meter_rests_once_its_peak_is_down_on_the_reading() {
    let mut meter = GrMeter::default();
    assert!(meter.at_rest(0.0), "nothing playing");
    assert!(!meter.at_rest(6.0));

    // It shows the reduction, its peak falling 0.8 dB a poll after it.
    meter.poll(6.0);
    assert_eq!((meter.gr, meter.peak), (6.0, 6.0));
    assert!(meter.at_rest(6.0), "a reading held");
    meter.poll(0.0);
    assert_eq!(meter.gr, 0.0);
    assert!((meter.peak - 5.2).abs() < 1e-12);
    let mut polls = 0;
    while !meter.at_rest(0.0) && polls < 100 {
        meter.poll(0.0);
        polls += 1;
    }
    assert_eq!((meter.peak, polls), (0.0, 7));
}

/// The bar asked for ten frames after each one the window drew, still or
/// not: a page drawn once a second, by the device watch, was drawn eleven
/// times a second for as long as a compressor was shown.
#[test]
fn the_meter_bar_asks_for_frames_only_while_it_moves() {
    let fx = with(|fx| fx.comp_on = true);
    let reading = |gain_reduction_db| {
        view(FxPanel {
            gain_reduction_db,
            ..track(Some(&fx))
        })
    };
    let mut frames = Frames::new(SIZE);
    let mut t = Instant::now();
    for _ in 0..3 {
        let still = frames.run(reading(0.0), Point::ORIGIN, &[redraw(t)]);
        assert_eq!(still.redraw, window::RedrawRequest::Wait, "at rest");
        t += Duration::from_secs(1);
    }

    // A reading that moves is followed at 20 Hz, and so is its peak.
    let moved = frames.run(reading(4.0), Point::ORIGIN, &[redraw(t)]);
    assert_eq!(moved.redraw, window::RedrawRequest::At(t + GrMeter::POLL));
    let mut polls = 0;
    loop {
        t += GrMeter::POLL;
        let reading = reading(if polls == 0 { 4.0 } else { 0.0 });
        let frame = frames.run(reading, Point::ORIGIN, &[redraw(t)]);
        polls += 1;
        if frame.redraw == window::RedrawRequest::Wait && polls > 1 {
            break;
        }
        assert!(polls < 50, "it comes to rest");
    }
    // A meter that gives no reading (NaN) has nothing to follow either.
    let none = frames.run(reading(f64::NAN), Point::ORIGIN, &[redraw(t)]);
    assert_eq!(none.redraw, window::RedrawRequest::Wait);
}

#[test]
fn the_gr_bar_deepens_from_the_accent_to_red() {
    assert_eq!(gr_color(0.0), Studio::ACCENT);
    assert_eq!(gr_color(1.0 / 1.6), Studio::RECORD);
    assert_eq!(gr_color(1.0), Studio::RECORD);
}

// ------------------------------------------------------ the panel's state

// Regression guard: the inspector built its FxPanel without a key, so
// selecting another take (or bus) reused the panel's live state — a held
// slider, the EQ analyzer's smoothed spectrum, adaptive ceiling and latched
// "has signal" flag — from the previous channel.
#[test]
fn selecting_another_channel_gives_the_fx_panel_fresh_state() {
    let fx = with(|fx| fx.comp_on = true);
    let at = {
        let mut ui = simulator(SIZE, view(track(Some(&fx))));
        slider_at(&mut ui, "Threshold", 0.5)
    };
    let other = |fx| FxPanel::new(FxTarget::Track { id: "t2", fx });

    // Held on t1, then t2 selected: t2's slider owes nothing.
    let mut frames = Frames::new(SIZE);
    let pressed = frames.run(view(track(Some(&fx))), at, &[press()]);
    assert_eq!(track_edits(&pressed.messages).len(), 1);
    let released = frames.run(view(other(Some(&fx))), at, &[release()]);
    assert!(released.messages.is_empty());

    // The same channel kept: the release commits.
    let mut frames = Frames::new(SIZE);
    let _ = frames.run(view(track(Some(&fx))), at, &[press()]);
    let released = frames.run(view(track(Some(&fx))), at, &[release()]);
    assert_eq!(released.messages, vec![Message::CommitFx]);

    // A bus with the same id is another channel too.
    let mut frames = Frames::new(SIZE);
    let _ = frames.run(view(track(Some(&fx))), at, &[press()]);
    let as_bus = FxPanel::new(FxTarget::Bus { id: "t1", fx: &fx });
    let released = frames.run(view(as_bus), at, &[release()]);
    assert!(released.messages.is_empty());
}

#[test]
fn a_held_slider_keeps_its_drag_through_another_cards_edit() {
    // A reorder or an edit elsewhere in the chain rebuilds the panel; the
    // card under the pointer keeps its hold (cards are keyed by kind).
    let on = with(|fx| {
        fx.comp_on = true;
        fx.gate_on = true;
    });
    let at = {
        let mut ui = simulator(SIZE, view(track(Some(&on))));
        slider_at(&mut ui, "Attack", 0.5)
    };
    let mut frames = Frames::new(SIZE);
    let _ = frames.run(view(track(Some(&on))), at, &[press()]);
    // The compressor's threshold changes (another card); the gate's slider
    // is held on.
    let edited = TrackFx {
        comp: vocara_model::models::audio_fx::CompSettings {
            threshold_db: -30.0,
            ..on.comp
        },
        ..on.clone()
    };
    let moved = Point::new(at.x + 20.0, at.y);
    let frame = frames.run(
        view(track(Some(&edited))),
        moved,
        &[move_to(moved), release()],
    );
    let edits = track_edits(&frame.messages);
    assert_eq!(edits.len(), 1);
    assert!(edits[0].gate.attack_ms > 0.0);
    assert_eq!(frame.messages.last(), Some(&Message::CommitFx));
}

#[test]
fn a_power_button_changes_its_fill_linearly_over_130_ms() {
    use crate::ui::core::motion::Lerp;
    use crate::ui::core::widgets::animated::testing as anim;
    use crate::ui::core::widgets::controls::power_colors;

    // A colour laid over the frames' background.
    let over = |c: Color| Color {
        r: c.r * c.a + anim::BACKGROUND.r * (1.0 - c.a),
        g: c.g * c.a + anim::BACKGROUND.g * (1.0 - c.a),
        b: c.b * c.a + anim::BACKGROUND.b * (1.0 - c.a),
        a: 1.0,
    };
    let (off, _) = power_colors(false, false);
    let (on, _) = power_colors(true, false);
    let view = |on| power_toggle(on, EFFECT_KEYS, vec![Message::CommitFx]);
    let mut window = anim::Frames::new(Size::new(40.0, 20.0));
    // Inside the circle, clear of the glyph.
    let at = |w: &anim::Frames, c: Color| anim::near(w.pixel(Point::new(3.0, 9.0)), over(c));
    let t0 = Instant::now();
    window.frame(view(false), &[], t0);
    assert!(at(&window, off), "off");
    assert!(window.frame(view(true), &[], t0));
    assert!(at(&window, off), "it starts where it was");
    window.frame(view(true), &[], t0 + 65 * anim::MS);
    assert!(at(&window, off.lerp(on, 0.5)), "the fill is linear");
    assert!(!window.frame(view(true), &[], t0 + 130 * anim::MS));
    assert!(at(&window, on), "end");
}

// A quick A/B of an effect by its power button left it off: the second
// click was held as a double click's.
#[test]
fn an_effects_power_button_takes_both_clicks_of_a_double_click() {
    use crate::ui::core::widgets::animated::testing as anim;
    use crate::ui::core::widgets::confirm_dialog::settle;
    use crate::ui::core::widgets::held_modifiers;
    use crate::ui::core::widgets::last_press;
    use iced::Event;
    let click = [
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ];
    let view =
        |on: bool| held_modifiers::track(power_toggle(on, EFFECT_KEYS, vec![Message::CommitFx]));
    last_press::forget();
    let mut window = anim::Frames::new(Size::new(40.0, 20.0));
    window.point_at(Point::new(9.0, 9.0));
    let t0 = Instant::now() + settle() * 2;
    let _ = window.drawn(|| view(true), t0 - settle(), t0 - anim::MS);
    let (_, first) = pan_zoom::handled_at(t0, || window.frame_messages(view(true), &click, t0));
    assert_eq!(first, [Message::CommitFx]);
    let second = t0 + 100 * anim::MS;
    let _ = window.drawn(|| view(false), t0 + 16 * anim::MS, second - anim::MS);
    let (_, sent) = pan_zoom::handled_at(second, || {
        window.frame_messages(view(false), &click, second)
    });
    assert_eq!(sent, [Message::CommitFx], "switched back");
}

// A double click put an FX parameter back at its module's default, and
// nothing said so.
#[test]
fn a_parameter_slider_says_a_double_click_resets_it() {
    use crate::ui::core::widgets::controls::with_reset_and_keys;
    use crate::ui::core::widgets::material_tooltip::testing::tip_reads;
    let row = |reset: bool| -> Element<'static, Message> {
        let slider = fx_slider("Threshold", -20.0, -60.0, 0.0, "dB", |_| Message::CommitFx);
        let slider = if reset {
            slider.reset_to(-18.0)
        } else {
            slider
        };
        container(slider).padding(10).width(300).into()
    };
    let size = Size::new(320.0, 120.0);
    // On the slider, right of the 62 px label.
    let at = Point::new(130.0, 10.0 + SLIDER_HEIGHT / 2.0);
    let tip = with_reset_and_keys("Threshold", EFFECT_SLIDER_KEYS);
    assert!(tip_reads(size, at, row(true), &tip));
    assert!(!tip_reads(size, at, row(false), &tip));
}

// ------------------------------------------------------- from the keyboard

// No key moved an effect's value.
#[test]
fn a_key_moves_each_slider_by_what_its_readout_shows_and_a_run_is_saved_once() {
    use crate::ui::core::widgets::animated::testing::MS;
    use crate::ui::core::widgets::focus_ring::testing::{key, up};
    use crate::ui::core::widgets::focus_ring::RUN_END;
    use crate::ui::core::widgets::focus_traversal::page_scope;
    use crate::ui::core::widgets::focus_traversal::testing::Window;
    use iced::keyboard::key::Named;

    let fx = with(|fx| {
        (fx.comp_on, fx.de_esser_on, fx.gate_on) = (true, true, true);
        (fx.delay_on, fx.saturation_on, fx.doubler_on) = (true, true, true);
        (fx.limiter_on, fx.reverb_on) = (true, true);
    });
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    let mut window = Window::new(SIZE, || page_scope(view(track(Some(&fx)))));
    // (The first "Delay" is the module's name.)
    let mut nth = std::collections::HashMap::from([("Delay", 1)]);
    for (i, (label, value, unit, min, max)) in sliders(&fx).into_iter().enumerate() {
        let n = nth.entry(label).or_default();
        let row = text_at(&mut ui, label, *n).unwrap_or_else(|| panic!("{label} {n}"));
        *n += 1;
        window.reach(Point::new(W / 2.0, row.center_y()));
        let mut moved = |event| {
            let sent = window.does(event);
            assert_eq!(sent.len(), track_edits(&sent).len(), "{label}: {sent:?}");
            let to = track_edits(&sent).last().map(|fx| sliders(fx)[i].1);
            // Its own value, and no other.
            let expected = to.map(|to| {
                let mut all = sliders(&fx);
                all[i].1 = to;
                all
            });
            assert_eq!(track_edits(&sent).last().map(sliders), expected);
            to
        };
        // (↑ and ↓ go on to the one over or under it.)
        for (event, toward) in [(Named::ArrowRight, 1.0), (Named::ArrowLeft, -1.0)] {
            let end = if toward > 0.0 { max } else { min };
            let to = moved(key(event));
            if value == end {
                assert_eq!(to, None, "{label}, at its end");
                continue;
            }
            let to = to.unwrap_or_else(|| panic!("{label} does not move"));
            assert!((to - value) * toward > 0.0, "{label}: {value} to {to}");
            assert_ne!(fx_value_label(to, unit), fx_value_label(value, unit));
        }
        assert_eq!(moved(key(Named::Home)), (value != min).then_some(min));
        assert_eq!(moved(key(Named::End)), (value != max).then_some(max));
        window.does(up(Named::End));
        assert_eq!(window.wait(RUN_END - MS), []);
        assert_eq!(window.wait(MS), [Message::CommitFx], "{label}");
    }
}

// From one end to the other, each key changes what is read.
#[test]
fn no_key_that_moves_a_value_leaves_its_readout_as_it_was() {
    use crate::ui::core::widgets::focus_ring::{by_range, Step};
    for (label, _, unit, min, max) in sliders(&TrackFx::flat()) {
        let next = by_range(min, max, |v| fx_shown(v, unit));
        for (step, from, end) in [
            (Step::Up, min, max),
            (Step::Down, max, min),
            (Step::FarUp, min, max),
            (Step::FarDown, max, min),
        ] {
            let mut at = from;
            let mut keys = 0;
            while at != end {
                let to = next(at, step);
                let read = |v| fx_value_label(v, unit);
                assert_ne!(read(to), read(at), "{label}: {at} to {to}, {step:?}");
                at = to;
                keys += 1;
                assert!(keys <= 300, "{label} is too long to go through, {step:?}");
            }
        }
    }
}

// An EQ band answered the pointer alone.
#[test]
fn the_keys_move_an_eq_band_by_frequency_gain_and_width_and_show_what_it_is_at() {
    use crate::ui::core::widgets::animated::testing::MS;
    use crate::ui::core::widgets::focus_ring::testing::{key, shift, up, with as keyed};
    use crate::ui::core::widgets::focus_ring::RUN_END;
    use crate::ui::core::widgets::focus_traversal::page_scope;
    use crate::ui::core::widgets::focus_traversal::testing::Window;
    use iced::keyboard::{key::Named, Modifiers};

    let fx = with(|fx| {
        fx.eq_on = true;
        fx.eq[2] = EqBand {
            freq: 1000.0,
            gain_db: -4.2,
            q: 2.0,
            enabled: false,
            ..fx.eq[2]
        };
    });
    let well = eq_box(&mut simulator(SIZE, view(track(Some(&fx)))));
    let h = plot_height(f64::from(EQ_HEIGHT));
    let dot = band_dot(&fx.eq[2], f64::from(well.width), h);
    let mut window = Window::new(SIZE, || page_scope(view(track(Some(&fx)))));
    // Where a drag shows the band's readout: the well's far top corner, the
    // left one from a band right of its middle.
    let pill = |window: &mut Window<_>| {
        let corner = Point::new(well.x + 11.0, well.y + 12.0);
        window.frames.pixel(corner)
    };
    // Past where a drag's ends: its width.
    let width = |window: &mut Window<_>| {
        let past = Point::new(well.x + 125.0, well.y + 12.0);
        window.frames.pixel(past)
    };
    let (without, no_width) = (pill(&mut window), width(&mut window));
    window.reach(Point::new(well.x + dot.x as f32, well.y + dot.y as f32));
    window.wait(MS);
    assert_ne!(pill(&mut window), without, "it reads what it is at");
    assert_ne!(width(&mut window), no_width, "and how wide it is");

    let (option, wide) = (Modifiers::ALT, Modifiers::ALT | Modifiers::SHIFT);
    let third = |octaves: f64| 1000.0 * octaves.exp2();
    for (event, (freq, gain_db, q)) in [
        (key(Named::ArrowRight), (third(1.0 / 6.0), -4.2, 2.0)),
        (key(Named::ArrowLeft), (third(-1.0 / 6.0), -4.2, 2.0)),
        (shift(Named::ArrowLeft), (500.0, -4.2, 2.0)),
        (key(Named::ArrowUp), (1000.0, -4.0, 2.0)),
        (key(Named::ArrowDown), (1000.0, -4.5, 2.0)),
        (key(Named::PageUp), (1000.0, -3.0, 2.0)),
        (key(Named::End), (1000.0, EQ_MAX_DB, 2.0)),
        (
            keyed(Named::ArrowUp, option, false),
            (1000.0, -4.2, 1.25f64.exp2()),
        ),
        (keyed(Named::ArrowDown, wide, false), (1000.0, -4.2, 1.0)),
    ] {
        let sent = window.does(event.clone());
        let [edit] = &track_edits(&sent)[..] else {
            panic!("{event:?}: {sent:?}");
        };
        let band = edit.eq[2];
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        assert!(
            near(band.freq, freq) && near(band.gain_db, gain_db) && near(band.q, q),
            "{event:?}: {band:?}"
        );
        assert!(band.enabled, "as a drag switches it on");
        assert_eq!(edit.eq[1], fx.eq[1]);
    }
    window.does(up(Named::ArrowDown));
    assert_eq!(window.wait(RUN_END), [Message::CommitFx]);
}

/// Its button said that ↑ and ↓ go through its settings, and ↓ went to the
/// Compressor; and with the ring on a band nothing named the keys for its width.
#[test]
fn the_equalizer_and_its_bands_say_what_the_keys_do() {
    use crate::ui::core::widgets::animated::testing::MS;
    use crate::ui::core::widgets::focus_ring::testing::key;
    use crate::ui::core::widgets::focus_traversal::page_scope;
    use crate::ui::core::widgets::focus_traversal::testing::Window;
    use crate::ui::core::widgets::material_tooltip::RING_TIP_WAIT;
    use iced::keyboard::key::Named;

    let fx = with(|fx| (fx.eq_on, fx.comp_on) = (true, true));
    let well = eq_box(&mut simulator(SIZE, view(track(Some(&fx)))));
    let mut window = Window::new(SIZE, || page_scope(view(track(Some(&fx)))));
    // From what comes before the effects.
    let stops = window.stops::<Message>();
    let button = stops.iter().position(|stop| stop.group.is_some());
    for _ in 0..button.expect("the Equalizer's button") {
        window.does::<Message>(key(Named::Tab));
    }
    let mut goes_to = |named, hint: &str| {
        window.does::<Message>(key(named));
        window.wait::<Message>(RING_TIP_WAIT);
        window.wait::<Message>(200 * MS);
        let hints = [EQ_KEYS, EQ_BAND_KEYS, EFFECT_KEYS, EFFECTS_KEYS];
        let up = hints.map(|hint| window.reads::<Message>(hint));
        assert_eq!(up, hints.map(|it| it == hint), "{hint:?}");
        window.ring().expect("a ring").center()
    };
    assert!(goes_to(Named::Tab, EQ_KEYS).y < well.y);
    assert!(goes_to(Named::ArrowDown, EFFECT_KEYS).y > well.y + well.height);
    goes_to(Named::ArrowUp, EQ_KEYS);
    for _ in 0..fx.eq.len() {
        assert!(well.contains(goes_to(Named::Tab, EQ_BAND_KEYS)));
    }
    goes_to(Named::Tab, EFFECT_KEYS);
}

// An effect's value could be set by eye only.
#[test]
fn each_effects_value_takes_what_is_typed_over_it_inside_its_ends() {
    use crate::ui::core::widgets::focus_traversal::page_scope;
    use crate::ui::core::widgets::focus_traversal::testing::Window;

    let fx = with(|fx| {
        (fx.comp_on, fx.de_esser_on, fx.gate_on) = (true, true, true);
        (fx.delay_on, fx.saturation_on, fx.doubler_on) = (true, true, true);
        (fx.limiter_on, fx.reverb_on) = (true, true);
    });
    let mut ui = simulator(SIZE, view(track(Some(&fx))));
    let mut window = Window::new(SIZE, || page_scope(view(track(Some(&fx)))));
    // (The first "Delay" is the module's name.)
    let mut nth = std::collections::HashMap::from([("Delay", 1)]);
    for (i, (label, value, unit, min, max)) in sliders(&fx).into_iter().enumerate() {
        let n = nth.entry(label).or_default();
        let row = text_at(&mut ui, label, *n).unwrap_or_else(|| panic!("{label} {n}"));
        *n += 1;
        let at = Point::new(W - 14.0 - 20.0, row.center_y());
        let mut typed = |text: &str| {
            let sent = window.type_over(at, text);
            if sent.is_empty() {
                return None;
            }
            assert_eq!(sent.last(), Some(&Message::CommitFx), "{label}");
            let edits = track_edits(&sent);
            assert_eq!((edits.len(), sent.len()), (1, 2), "{label}: {sent:?}");
            Some(sliders(&edits[0])[i].1)
        };
        // What it reads at another value is that value, as near as it reads.
        let other = [min, max].into_iter().find(|end| *end != value).unwrap();
        let near = value + (other - value) / 3.0;
        let shown = fx_value_label(near, unit);
        let set = typed(&shown).unwrap_or_else(|| panic!("{label}: {shown}"));
        assert_eq!(fx_value_label(set, unit), shown, "{label}");
        assert_eq!(typed("99999"), Some(max), "{label}");
        let under = if min < 0.0 { "-999" } else { "-1" };
        assert_eq!(typed(under), Some(min), "{label}");
        assert_eq!(typed("a lot"), None, "{label}");
    }
}

#[test]
fn a_typed_value_is_read_in_its_unit() {
    for (text, unit, value) in [
        ("800", "Hz", 800.0),
        ("1.2 kHz", "Hz", 1200.0),
        ("1.2k", "Hz", 1200.0),
        ("0,5", "ms", 0.5),
        ("1.5 s", "ms", 1500.0),
        ("4", ":1", 4.0),
        ("4.0 : 1", ":1", 4.0),
        ("35", "%", 0.35),
        ("35 %", "%", 0.35),
        ("\u{2212}0.3 dB", "dB", -0.3),
    ] {
        let read = typed_fx(text, unit).unwrap_or_else(|| panic!("{text}"));
        assert!((read - value).abs() < 1e-9, "{text}: {read}");
    }
    for (text, unit) in [("-\u{221E}", "dB"), ("3 ms", "Hz"), ("1:2", ":1")] {
        assert_eq!(typed_fx(text, unit), None, "{text}");
    }
}
