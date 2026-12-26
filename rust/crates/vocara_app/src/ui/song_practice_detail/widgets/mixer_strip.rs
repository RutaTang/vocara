//! Port of `ui/song_practice_detail/widgets/mixer_strip.dart`: the Mixer tab
//! of the bottom dock — one console-style channel strip per track (mute /
//! solo / pan / a vertical volume fader with its meters / the dB field /
//! output routing), aligned left-to-right like a mixing desk, then the FX
//! buses, then the master strip and the add-bus tile; with the native
//! effects engine, the input strip (record and input monitoring, the
//! monitor level, the record gain over the input's meter) leads. The
//! selected channel is lit; clicking a strip selects it, and a right click
//! opens its menu (delete; a bus's rename and delete).
//!
//! Drawn as the approved mixer mockup draws it (`DESIGN.md`, Mixer strip):
//! strips 84 px wide (the input 72, the master 104) on the desk's darker
//! ground, each with its 3 px colour cap, its name, M / S (the input: R /
//! I), the pan knob and its value, the fader (`controls::draw_fader`) and
//! its meters (`controls::draw_meter`), the dB field and the output's
//! pop-up; the groups (input | takes | buses | master) split by a 1 px
//! divider. The engine reports no per-channel level, so the take, bus and
//! master meters stand empty; the input's reads the live input.
//!
//! # Plain data in, messages out
//!
//! The Dart desk read the view model. Here it takes what it shows
//! ([`MixerStrip`]) and reports a [`Message`] per call the Dart desk made,
//! which the screen routes to the same method (see [`Message`]'s variants
//! for each one's Dart call). A fader or knob reports live edits on every
//! move and its commit once on release.
//!
//! Each strip keeps its widget state by what it shows (Dart keyed them
//! `track:<id>`, `bus:<id>` and `master`): unkeyed, a strip removed before
//! one being dragged handed that fader's state, and the rest of its drag, to
//! the next lane's strip, and the master's drag stopped following the
//! pointer as a take came or went.
//!
//! A trackpad's two-finger swipe reached Flutter as a pan-zoom gesture,
//! which the faders' and knobs' drags (`kPointerDragDevices`) left to the
//! desk's scroll; iced hands it over as wheel events (with their phases,
//! `widgets::pan_zoom`), which the faders and knobs take none of, and the
//! desk's horizontal view drags and flings with it (`fading_scrollbar`).
//!
//! # Differences from Flutter
//!
//! - `StableSubtree` kept unchanged strips from rebuilding at pointer rate;
//!   iced rebuilds the view, and each fader's drawing is cached by its
//!   level, so a tick redraws the one fader that moved (see
//!   `core::widgets::stable_subtree`).
//! - Unmounting mid-drag: Dart saved a fader's level when a sideways wheel
//!   scrolled its strip out of the lazy list. iced's strip list is not lazy:
//!   the strip stays while the list scrolls, and the release that ends the
//!   drag reaches it wherever the pointer is. A strip the screen stops
//!   showing mid-drag owes its commit to the screen.
//! - No pointer cancel or second finger reaches a desktop mouse control, so
//!   those Dart cases have no counterpart.
//! - A strip's right-click menu is its lane's (colour, rename, duplicate,
//!   delete; `track_context_menu`), and the desk reports its rows as the
//!   lane menu's actions ([`Message::TrackMenu`] / [`Message::BusMenu`]):
//!   the rename and delete prompts are the host's, where the Dart desk
//!   opened `showRenameDialog` / `confirmDeleteBus` and then called the
//!   mixer. A take's delete moved from its strip's trash icon to its right
//!   click menu (the bus's always had one).

#[cfg(test)]
mod tests;

use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use crate::ui::core::text;
use iced::alignment::Horizontal;
use iced::border::Radius;
use iced::widget::canvas::{self, Geometry, LineCap, Path, Stroke};
use iced::widget::text::Wrapping;
use iced::widget::{
    canvas as canvas_widget, center, column, container, responsive, row, stack, Column, Space,
};
use iced::{
    mouse, Background, Border, Color, Element, Length, Padding, Point, Rectangle, Renderer, Size,
    Theme,
};
use vocara_model::models::audio_track::AudioTrack;
use vocara_model::models::fx_bus::FxBus;
use vocara_services::app_settings_service::AppSettingsService;

use super::left_panel::MASTER;
use super::mixer_shared::{keyed_row, menu_width, tap, MenuItem, Opens, PopupMenu};
use super::track_context_menu::{
    bus_context_menu, strip_track_menu, BusAction, BusMenu, BusSubtitles, TrackAction, TrackMenu,
};
use super::track_row::{bus_auto_color, bus_color, colour_menu, take_color};
use crate::ui::core::theme::{self, alpha, font, radius, type_scale, Studio};
use crate::ui::core::widgets::animated::{animated_container, Decoration};
use crate::ui::core::widgets::button::{self, button};
use crate::ui::core::widgets::controls::{
    draw_fader, draw_meter, labelled, msr_button, with_reset_and_keys, MsrKind, Released,
    FADER_CAP, FADER_METER_GAP, FADER_WIDTH, METER_GAP, METER_WIDTH,
};
use crate::ui::core::widgets::each::each;
use crate::ui::core::widgets::fading_scrollbar::{scrollable, Fading};
use crate::ui::core::widgets::focus_ring::{even, stop, Step, Steps};
use crate::ui::core::widgets::focus_traversal::strip_of;
use crate::ui::core::widgets::gesture::{drag_from, is_reset, pointer, tap_time};
use crate::ui::core::widgets::line_icon::{glyphs, line_icon_inherit};
use crate::ui::core::widgets::material_tooltip::{material_tooltip, told_apart_tooltip};
use crate::ui::core::widgets::opacity_layer::opacity_layer;
use crate::ui::core::widgets::painter::{Drawn, KeyedCache};
use crate::ui::core::widgets::studio_controls::{
    fader_db, level_step, minus_sign, signed_fixed, studio_pan_knob, typed_level, FADER_TIP,
    LEVEL_STEPS, PAN_KNOB_SIZE,
};
use crate::ui::core::widgets::studio_text::studio_text;
use crate::ui::core::widgets::typed_value::{decibels, typed_value, Ask};
use crate::ui::song_practice_detail::view_model::mixer_controller::bus_route_would_cycle;

/// The desk's data: the Dart widget's `tracks`, and what it read from the
/// view model.
#[derive(Debug, Clone, Copy)]
pub struct MixerStrip<'a> {
    /// One strip each, left to right.
    pub tracks: &'a [Arc<AudioTrack>],
    /// `vm.mixer.fxBuses`.
    pub buses: &'a [Arc<FxBus>],
    /// Every take of the practice, of the interpretations not shown too, for
    /// what tells two buses of one name apart in the output menus
    /// ([`BusSubtitles`]).
    pub takes: &'a [Arc<AudioTrack>],
    /// `vm.mixer.supportsEffects`: the mic-input strip, the bus section and
    /// the add-bus tile are only meaningful on the native engine (device I/O,
    /// monitoring, effects).
    pub supports_effects: bool,
    /// `vm.selectedTrackId`.
    pub selected_track_id: Option<&'a str>,
    /// `vm.selectedBusId`.
    pub selected_bus_id: Option<&'a str>,
    /// `vm.mixer.masterVolume`.
    pub master_volume: f64,
    /// What the mic-input strip shows.
    pub mic: MicInput,
}

/// The mic-input strip's data: the global audio settings it is wired to and
/// the shared input meter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MicInput {
    /// `settings.recordGainDb`.
    pub record_gain_db: f64,
    /// `settings.monitorGain` (0..1).
    pub monitor_gain: f64,
    /// `settings.monitorAllowed`: hearing yourself is possible on this
    /// output (not a speaker that would feed back).
    pub monitor_allowed: bool,
    /// `settings.suggestHeadphonesMark`: a locked monitor can be unlocked by
    /// marking the output as headphones in Settings.
    pub suggest_headphones_mark: bool,
    /// `vm.recording.inputLevel` (0..1).
    pub input_level: f64,
    /// `vm.recording.inputMonitorEnabled`: the mic is armed (I lit).
    pub monitoring: bool,
    /// A take in flight, recording or still arming (R lit; a press ends
    /// it), as the toolbar's Record reads it.
    pub taking: bool,
}

impl Default for MicInput {
    fn default() -> Self {
        Self {
            record_gain_db: AppSettingsService::RECORD_GAIN_MIN_DB,
            monitor_gain: 0.0,
            monitor_allowed: true,
            suggest_headphones_mark: false,
            input_level: 0.0,
            monitoring: false,
            taking: false,
        }
    }
}

/// What the desk reports: each the call the Dart desk made.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// `vm.selectTrack(id)`: a take's strip was clicked.
    SelectTrack { id: String },
    /// `vm.selectBus(id)`: a bus's strip was clicked, or right-clicked for
    /// its menu.
    SelectBus { id: String },
    /// A take's strip was right-clicked for its menu: the take is selected
    /// as the menu opens, as the arrange's lanes select theirs, a clip
    /// selected on it staying so. The menu opened over another take's
    /// selection, offering to delete a take the inspector did not show.
    SelectTrackForMenu { id: String },
    /// `vm.mixer.toggleMute(id)`.
    ToggleMute { id: String },
    /// `vm.mixer.toggleSolo(id)`.
    ToggleSolo { id: String },
    /// `vm.mixer.setTrackVolumeLive(id, volume)`.
    SetTrackVolumeLive { id: String, volume: f64 },
    /// `vm.mixer.commitTrackVolume()`: a take's fader or pan knob released.
    CommitTrackVolume,
    /// `vm.mixer.setTrackPanLive(id, pan)`.
    SetTrackPanLive { id: String, pan: f64 },
    /// `vm.mixer.setTrackBus(id, busId)`: a take's output (`None` = master).
    SetTrackBus { id: String, bus_id: Option<String> },
    /// A row of a take strip's right-click menu
    /// (`track_context_menu::strip_track_menu`): the lane menu's action on
    /// take `id`, as the host runs it from the lane.
    TrackMenu { id: String, action: TrackAction },
    /// `vm.mixer.toggleBusMute(id)`.
    ToggleBusMute { id: String },
    /// `vm.mixer.toggleBusSolo(id)`.
    ToggleBusSolo { id: String },
    /// `vm.mixer.setBusVolumeLive(id, volume)`.
    SetBusVolumeLive { id: String, volume: f64 },
    /// `vm.mixer.setBusPanLive(id, pan)`.
    SetBusPanLive { id: String, pan: f64 },
    /// `vm.commitFx()`: a bus's fader or pan knob released.
    CommitFx,
    /// `vm.mixer.setBusOutput(id, output)`: a bus's output (`None` =
    /// master).
    SetBusOutput {
        id: String,
        output_bus_id: Option<String>,
    },
    /// A row of a bus strip's right-click menu, the bus lane's
    /// (`track_context_menu::bus_context_menu`): its action on bus `id`,
    /// as the host runs it from the lane (Rename asks for a name, Delete
    /// asks first: the bus's FX chain and every send into it go with it,
    /// with no undo).
    BusMenu { id: String, action: BusAction },
    /// `vm.mixer.createBus()`: the add-bus tile.
    CreateBus,
    /// `vm.mixer.setMasterVolumeLive(gain)`.
    SetMasterVolumeLive { gain: f64 },
    /// `vm.mixer.commitMasterVolume()`.
    CommitMasterVolume,
    /// `vm.appSettings.setRecordGainDbLive(db)`.
    SetRecordGainDbLive { db: f64 },
    /// `vm.appSettings.setMonitorGainLive(gain)`.
    SetMonitorGainLive { gain: f64 },
    /// `vm.appSettings.commitAudioGains()`: the record gain's fader or the
    /// monitor knob released.
    CommitAudioGains,
    /// The input strip's R with no take in flight: start one, as the
    /// toolbar's Record does (`recording.startRecording`).
    StartRecording,
    /// R while a take is recording or arming: end (or cancel) it
    /// (`vm.stopRecording`).
    StopRecording,
    /// The input strip's I: arm or disarm the mic, as the toolbar's input
    /// monitoring does (`recording.toggleInputMonitor`).
    ToggleInputMonitor,
}

/// A strip's key in the desk (Dart's `ValueKey`s; the rest by place).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StripKey {
    Mic,
    MicRule,
    Track(u64),
    BusRule,
    Bus(u64),
    AddBus,
    MasterRule,
    Master,
}

fn id_key(id: &str) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
}

/// Inner strip height (px) below which a strip switches to its scrolling
/// fallback: the strip's fixed rows — the 3 px cap, the 26 px name, the M /
/// S row (18 + 8), the pan knob with its label (26 + 2 + 10 + 6), the fader
/// area's padding (4 + 6), the 20 px dB field and the 30 px output row,
/// 159 px in all — plus ~56 px of minimum usable fader travel.
pub const STRIP_MIN_CONTENT_HEIGHT: f32 = 215.0;

/// Fixed fader height used in the squeezed scrolling fallback, where the
/// column's height is unbounded so the fader cannot fill it.
pub const SQUEEZED_FADER_HEIGHT: f32 = 120.0;

/// A channel strip's width (`DESIGN.md`, Mixer strip), the input strip's
/// and the master's.
pub const STRIP_WIDTH: f32 = 84.0;
pub const INPUT_STRIP_WIDTH: f32 = 72.0;
pub const MASTER_STRIP_WIDTH: f32 = 104.0;
/// The gap between two strips.
pub const STRIP_GAP: f32 = 6.0;
/// The desk's padding.
pub const DESK_PADDING: Padding = Padding {
    top: 10.0,
    right: 12.0,
    bottom: 10.0,
    left: 12.0,
};
/// The add-bus tile's width.
pub const ADD_BUS_WIDTH: f32 = 40.0;

/// The desk's background (`#131316`).
const DESK: Color = Color::from_rgb8(0x13, 0x13, 0x16);
/// A strip's inset outline, and a selected strip's fill and outline.
const STRIP_EDGE: Color = Color::from_rgb8(0x24, 0x24, 0x2B);
const SELECTED_FILL: Color = Color::from_rgb8(0x20, 0x20, 0x26);
const SELECTED_EDGE: Color = Color::from_rgb8(0x4A, 0x4A, 0x54);

/// The fader's scale ticks, from the top (the mockup's).
pub const FADER_TICKS: [f32; 7] = [0.0, 0.125, 0.25, 0.375, 0.5, 0.75, 1.0];

/// The text of the add-bus tile.
pub const ADD_BUS_LABEL: &str = "Bus";

impl<'a> MixerStrip<'a> {
    /// The desk over `tracks` and `buses`: nothing selected, the master at
    /// unity, no effects engine.
    pub fn new(tracks: &'a [Arc<AudioTrack>], buses: &'a [Arc<FxBus>]) -> Self {
        Self {
            tracks,
            buses,
            takes: tracks,
            supports_effects: false,
            selected_track_id: None,
            selected_bus_id: None,
            master_volume: 1.0,
            mic: MicInput::default(),
        }
    }

    /// The desk: a horizontally scrolling row of strips on the desk's
    /// background — the input | the takes | the buses | the master, the
    /// groups split by a 1 px divider, then the add-bus tile.
    pub fn view(self) -> Element<'a, Message> {
        let buses = self.buses;
        // Nothing to mix. Not on the native engine: its input strip holds
        // the record gain and the monitor level, which want setting before
        // the first take (a cappella, or a song with nothing imported yet).
        if self.tracks.is_empty() && buses.is_empty() && !self.supports_effects {
            return container(center(
                text("No tracks yet")
                    .size(type_scale::BODY)
                    .color(Studio::TEXT_FAINT),
            ))
            .style(theme::fill(DESK))
            .into();
        }
        let told_apart = Rc::new(BusSubtitles::of(buses, self.takes));
        let mut desk = keyed_row().height(Length::Fill).padding(DESK_PADDING);
        // The input strip: the live input's meter, record gain and monitor
        // (hear-yourself) gain, record and input monitoring. Only
        // meaningful on the native engine (device I/O + monitoring).
        if self.supports_effects {
            desk = desk.push(StripKey::Mic, gap_after(input_channel(self.mic)));
            // The buses' or the master's divider follows by itself where
            // there are no takes to split from: an empty song's two stood
            // side by side.
            if !self.tracks.is_empty() {
                desk = desk.push(StripKey::MicRule, divider());
            }
        }
        for t in self.tracks {
            let selected =
                self.selected_track_id == Some(t.id.as_str()) && self.selected_bus_id.is_none();
            // Backing tracks stay dry → no output routing.
            let routes: &[Arc<FxBus>] = if t.is_backing() { &[] } else { buses };
            let strip = gap_after(track_channel(
                t,
                track_accent(t),
                selected,
                routes,
                Rc::clone(&told_apart),
            ));
            desk = desk.push(
                StripKey::Track(id_key(&t.id)),
                container(strip).id(strip_id(&t.id)),
            );
        }
        // FX buses (DAW groups). Only meaningful on the native effects
        // engine.
        if self.supports_effects && !buses.is_empty() {
            desk = desk.push(StripKey::BusRule, divider());
            for b in buses {
                let selected = self.selected_bus_id == Some(b.id.as_str());
                let strip = gap_after(bus_channel(b, selected, buses, Rc::clone(&told_apart)));
                desk = desk.push(
                    StripKey::Bus(id_key(&b.id)),
                    container(strip).id(strip_id(&b.id)),
                );
            }
        }
        // The master bus strip — the whole mix sums here.
        desk = desk.push(StripKey::MasterRule, divider()).push(
            StripKey::Master,
            gap_after(master_channel(self.master_volume)),
        );
        if self.supports_effects {
            desk = desk.push(StripKey::AddBus, add_bus_tile());
        }
        // The horizontal `ListView`, under a bar that is up whenever the
        // strips go on out of sight: Dart's had none, and with a dozen takes
        // nothing said that the buses and the master were there.
        container(
            scrollable(desk)
                .horizontal()
                .fading()
                .always_shown()
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::fill(DESK))
        .into()
    }
}

/// What a new strip is found by, to scroll the desk to it
/// ([`in_view`](crate::ui::core::widgets::in_view)): the take's or the bus's
/// with this `id`.
pub(super) fn strip_id(id: &str) -> iced::widget::Id {
    format!("strip {id}").into()
}

/// `strip`, a stop of the keyboard's, with what lies in it as one stop of Tab's
/// (`focus_traversal::strip_of`).
fn by_keys<'a>(strip: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    strip_of(
        "strips",
        material_tooltip(strip, STRIP_KEYS, 6.0).for_ring(),
    )
}

/// What a strip says of the keys while it has the ring: Tab goes on past what is
/// in it, and its fader is set across, not along it.
pub const STRIP_KEYS: &str = "\u{2191} and \u{2193} go through its controls,\n\u{2190} and \
     \u{2192} change one or go to other strips";

/// How the keys come to set a strip's fader or knob, its tooltip's last line.
pub const STRIP_SLIDER_KEYS: &str =
    "Tab to the strip and \u{2193} to this to use \u{2190} and \u{2192}";

/// A strip and the gap after it.
fn gap_after<'a>(strip: Element<'a, Message>) -> Element<'a, Message> {
    container(strip)
        .height(Length::Fill)
        .padding(Padding {
            right: STRIP_GAP,
            ..Padding::ZERO
        })
        .into()
}

/// The 1 px `BORDER` divider between groups, 6 px clear of the strip
/// before it (after its gap) and 12 of the one after.
fn divider<'a>() -> Element<'a, Message> {
    container(
        container(Space::new())
            .width(1)
            .height(Length::Fill)
            .style(theme::fill(Studio::BORDER)),
    )
    .height(Length::Fill)
    .padding(Padding {
        top: 0.0,
        right: 12.0,
        bottom: 0.0,
        left: 6.0,
    })
    .into()
}

/// A take strip's colour cap: its lane's colour in the arrange
/// (`track_row::take_color`), so the strip and the lane read as one
/// channel.
pub fn track_accent(track: &AudioTrack) -> Color {
    take_color(track)
}

/// A bus strip's colour cap: its lane's (`track_row::bus_color`).
pub fn bus_accent(bus: &FxBus) -> Color {
    bus_color(bus)
}

/// Display name of the bus `id` routes to, or [`MASTER`] when it's
/// none/missing.
pub fn bus_name<'b>(buses: &'b [Arc<FxBus>], id: Option<&str>) -> &'b str {
    id.and_then(|id| buses.iter().find(|b| b.id == id))
        .map_or(MASTER, |b| b.name.as_str())
}

/// A strip's frame (`DESIGN.md`, Mixer strip): `width` wide, radius 6,
/// `SURFACE` with an inset `#24242B` outline (selected: `#202026` with
/// `#4A4A54`), the 3 px colour cap along its top.
fn strip_frame<'a>(
    content: Element<'a, Message>,
    width: f32,
    cap: Color,
    selected: bool,
) -> Element<'a, Message> {
    let cap =
        container(Space::new().width(Length::Fill).height(3)).style(move |_| container::Style {
            background: Some(Background::Color(cap)),
            border: Border {
                radius: Radius {
                    top_left: radius::WELL,
                    top_right: radius::WELL,
                    bottom_right: 0.0,
                    bottom_left: 0.0,
                },
                ..Border::default()
            },
            ..container::Style::default()
        });
    container(
        column![cap, content]
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(width)
    .height(Length::Fill)
    .style(move |_| {
        theme::boxed(
            Some(if selected {
                SELECTED_FILL
            } else {
                Studio::SURFACE
            }),
            radius::WELL,
            Some(if selected { SELECTED_EDGE } else { STRIP_EDGE }),
        )
    })
    .into()
}

/// `_StripBody`: at normal dock heights, the plain column — the fader fills
/// the leftover height, console style. Squeezed below
/// [`STRIP_MIN_CONTENT_HEIGHT`], a vertically scrollable column with the
/// fader at a fixed height instead, rather than collapsing the fader to
/// nothing and clipping the dB field and the output.
fn strip_body<'a>(build: impl Fn(bool) -> Vec<Element<'a, Message>> + 'a) -> Element<'a, Message> {
    responsive(move |size| {
        if size.height >= STRIP_MIN_CONTENT_HEIGHT {
            Column::with_children(build(false))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Horizontal::Center)
                .into()
        } else {
            scrollable(
                Column::with_children(build(true))
                    .width(Length::Fill)
                    .align_x(Horizontal::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .fading()
            .into()
        }
    })
    .into()
}

/// The fader slot inside a strip column (its 4 / 6 px padding): fills the
/// leftover height at normal dock heights, a fixed (still usable) height in
/// the squeezed fallback.
fn fader_slot<'a>(squeezed: bool, child: Element<'a, Message>) -> Element<'a, Message> {
    container(child)
        .width(Length::Fill)
        .height(if squeezed {
            Length::Fixed(SQUEEZED_FADER_HEIGHT + 10.0)
        } else {
            Length::Fill
        })
        .padding(Padding {
            top: 4.0,
            right: 0.0,
            bottom: 6.0,
            left: 0.0,
        })
        .align_x(Horizontal::Center)
        .into()
}

/// A strip's name: 26 px, 11 px medium, centred, cut in the middle where
/// it is too long, so its end still tells a bus from its copy (white when
/// the strip is selected); cut, it shows whole in a tooltip. Cut at the
/// end, "Long Reverb Hall Bus Name" and its copy both read "Long Rever…".
/// 4 px either side: "Take … 2 copy" has no room in less of the strip, and
/// "Take … copy" is what other copies of a take's copies read. `about`, in
/// the tooltip, tells it from another strip's of its name.
fn title<'a>(label: &str, about: Option<&str>, selected: bool) -> Element<'a, Message> {
    let face = container(
        studio_text(label.to_string())
            .size(type_scale::LABEL)
            .font(font::MEDIUM)
            .line_height(iced::Pixels(type_scale::LINE))
            .color(if selected {
                Color::WHITE
            } else {
                Studio::TEXT_PRIMARY
            })
            .align_x(Horizontal::Center)
            .width(Length::Fill)
            .ellipsis_middle(),
    )
    .width(Length::Fill)
    .height(26)
    .padding(Padding::from([0, 4]))
    .center_y(26);
    told_apart_tooltip(face, label, about)
}

/// A strip's buttons row (M / S, R / I): 22 × 18, 3 px apart, 8 px above
/// the knob.
fn buttons_row<'a>(buttons: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    container(row(buttons).spacing(3)).height(18.0 + 8.0).into()
}

/// The pan knob and its value (26 px; 6 px under it).
fn knob_slot<'a>(knob: Element<'a, Message>) -> Element<'a, Message> {
    container(knob)
        .padding(Padding {
            bottom: 6.0,
            ..Padding::ZERO
        })
        .into()
}

/// What the buttons row and the knob slot take, for the master strip,
/// which has neither (its fader lines up with the others').
const BUTTONS_AND_KNOB: f32 = 18.0 + 8.0 + PAN_KNOB_SIZE + 2.0 + KNOB_LABEL_HEIGHT + 6.0;

/// A knob's value label's height: 10 px text on a 10 px line (`studio_text`'s
/// default line).
const KNOB_LABEL_HEIGHT: f32 = 10.0;

/// A strip's level as its dB field reads it: "−1.4", "0.0", "−∞".
pub fn strip_db(volume: f64) -> String {
    minus_sign(fader_db(volume))
}

/// The input strip's record gain as its dB field reads it: "+12.0",
/// "−3.5", and "0.0" for any gain that reads as zero (one just under it
/// read "−0.0").
pub fn record_gain_label(db: f64) -> String {
    signed_fixed(db, 1)
}

/// The dB field (`DESIGN.md`, Fader): 20 px, `INSET`, radius 4, 8 px in
/// from the strip's sides, 11 px tabular `TEXT_PRIMARY`.
/// Double-clicked, it is a field the value is typed in (`typed_value`): what
/// `read` makes of the text is set as `input`, the fader over it, sets it.
fn db_field<'a>(
    label: String,
    read: fn(&str) -> Option<f64>,
    input: &FaderInput<'a>,
) -> Element<'a, Message> {
    let (on_changed, on_change_end) = (input.on_changed.clone(), input.on_change_end.clone());
    let set = move |level| vec![on_changed(level), on_change_end.clone()];
    container(typed_value(
        container(
            studio_text(label.clone())
                .size(type_scale::LABEL)
                .line_height(iced::Pixels(type_scale::LINE))
                .tabular()
                .color(Studio::TEXT_PRIMARY)
                .wrapping(Wrapping::None),
        )
        .width(Length::Fill)
        .height(20)
        .center_x(Length::Fill)
        .center_y(20)
        .style(|_| theme::boxed(Some(Studio::INSET), radius::SMALL, None)),
        label,
        read,
        set,
        input.types.clone(),
    ))
    .padding(Padding::from([0, 8]))
    .width(Length::Fill)
    .into()
}

/// The output row (30 px): the output's pop-up, centred.
fn output_row<'a>(output: Option<Element<'a, Message>>) -> Element<'a, Message> {
    container(output.unwrap_or_else(|| Space::new().into()))
        .width(Length::Fill)
        .height(30)
        .center_x(Length::Fill)
        .center_y(30)
        .into()
}

/// A strip's output pop-up's face: 20 px, radius 4, `SURFACE_RAISED` with
/// an inset `BORDER_STRONG` outline (`CONTROL_ACTIVE` under the pointer
/// when it opens a menu), 10 px `TEXT_SECONDARY`, 8 px in; as wide as the
/// strip allows, a bus's name cut in the middle (its end tells it from its
/// copy), and whole in a tooltip while cut, as the strip's title and the
/// inspector's Output are: "Long…lipsis" could be read only by opening
/// the menu. `about`, there too, tells it from another of its name.
fn output_face<'a>(label: &str, about: Option<&str>, live: bool) -> Element<'a, Message> {
    let face = animated_container(
        studio_text(label.to_string())
            .size(type_scale::AXIS)
            .line_height(iced::Pixels(14.0))
            .color(Studio::TEXT_SECONDARY)
            .ellipsis_middle(),
        std::time::Duration::ZERO,
    )
    .height(20)
    .padding(Padding::from([0, 8]))
    .align((0.0, 0.0))
    .style(move |hovered| {
        Decoration::boxed(
            if hovered && live {
                Studio::CONTROL_ACTIVE
            } else {
                Studio::SURFACE_RAISED
            },
            radius::SMALL,
            Studio::BORDER_STRONG,
            1.0,
        )
    });
    told_apart_tooltip(face, label, about)
}

/// The output's pop-up, opening its destinations (Master first) in a menu
/// just below it, at least [`ROUTE_MENU_WIDTH`] wide and as wide as its
/// longest name needs ([`menu_width`]).
fn route_popup<'a>(
    label: &str,
    about: Option<String>,
    options: Vec<MenuItem<Message>>,
) -> Element<'a, Message> {
    let width = menu_width(&options, ROUTE_MENU_WIDTH);
    container(PopupMenu::new(
        output_face(label, about.as_deref(), true),
        options,
        width,
        Opens::BelowOnTap,
    ))
    .padding(Padding::from([0, 6]))
    .into()
}

/// An output that routes nowhere else (the backing's, a take's with no
/// bus, the master's): its face alone.
fn fixed_output<'a>(label: &str, about: Option<String>) -> Element<'a, Message> {
    container(output_face(label, about.as_deref(), false))
        .padding(Padding::from([0, 6]))
        .into()
}

/// The route and bus menus' width.
const ROUTE_MENU_WIDTH: f32 = 160.0;

/// A strip's fader and its meters: a fader column (`controls::draw_fader`)
/// and `meters` channel meters beside it (`controls::draw_meter`), as wide
/// as they are, as tall as the slot.
fn fader_meters<'a>(
    value: f64,
    meters: Vec<f32>,
    input: Option<FaderInput<'a>>,
) -> Element<'a, Message> {
    let width = fader_meters_width(meters.len());
    let value = value.clamp(0.0, 1.0);
    let used = input.as_ref().map(|input| {
        let on_changed = input.on_changed.clone();
        let steps = Steps::new(value, input.next, move |level| on_changed(level))
            .on_end(input.on_change_end.clone());
        let tip = with_reset_and_keys(input.tip, STRIP_SLIDER_KEYS);
        (steps, input.types.clone(), tip)
    });
    let fader = each(
        canvas_widget(VerticalFader {
            value,
            meters,
            input,
        })
        .width(width)
        .height(Length::Fill),
    );
    match used {
        Some((steps, types, tip)) => {
            material_tooltip(stop(fader).steps(steps).types(types), tip, 6.0)
                .for_pointer()
                .into()
        }
        None => fader,
    }
}

/// The width of a fader with `meters` meters beside it.
pub fn fader_meters_width(meters: usize) -> f32 {
    if meters == 0 {
        FADER_WIDTH
    } else {
        FADER_WIDTH
            + FADER_METER_GAP
            + meters as f32 * METER_WIDTH
            + (meters - 1) as f32 * METER_GAP
    }
}

/// A stereo channel's meters, at rest: the engine reports no per-channel
/// level, so a take's, a bus's and the master's meters stand empty.
const STEREO_AT_REST: [f32; 2] = [0.0, 0.0];

/// Where a key takes the record gain's fader from position `at`: by as much
/// in dB as a level's.
fn record_gain_step(at: f64, step: Step) -> f64 {
    let (fine, coarse) = LEVEL_STEPS;
    let next = even(
        AppSettingsService::RECORD_GAIN_MIN_DB,
        AppSettingsService::RECORD_GAIN_MAX_DB,
        fine,
        coarse,
    );
    record_gain_position(next(record_gain_at(at), step))
}

/// What a level's fader sends: `on_changed` its level, then `on_change_end`.
fn level_input<'a>(
    on_changed: impl Fn(f64) -> Message + 'a,
    on_change_end: Message,
) -> FaderInput<'a> {
    FaderInput {
        on_changed: Rc::new(on_changed),
        on_change_end,
        reset: 1.0,
        next: level_step,
        tip: FADER_TIP,
        types: Ask::default(),
    }
}

/// The record gain's position a text typed in its dB field says.
fn typed_record_gain(text: &str) -> Option<f64> {
    decibels(text).map(record_gain_position)
}

/// `_Channel`: a take's strip. A right click opens its menu (delete).
fn track_channel<'a>(
    t: &'a AudioTrack,
    accent: Color,
    selected: bool,
    buses: &'a [Arc<FxBus>],
    told_apart: Rc<BusSubtitles>,
) -> Element<'a, Message> {
    let id = t.id.as_str();
    let body = strip_body(move |squeezed| {
        let output = if !t.is_backing() && !buses.is_empty() {
            let routed = t.bus_id.as_deref();
            let mut options = vec![MenuItem::new(
                MASTER,
                vec![Message::SetTrackBus {
                    id: id.to_string(),
                    bus_id: None,
                }],
            )
            .subtitle(told_apart.master())
            .selected(routed.is_none())];
            for b in buses {
                options.push(
                    MenuItem::new(
                        b.name.clone(),
                        vec![Message::SetTrackBus {
                            id: id.to_string(),
                            bus_id: Some(b.id.clone()),
                        }],
                    )
                    .subtitle(told_apart.get(b))
                    .selected(routed == Some(b.id.as_str())),
                );
            }
            route_popup(
                bus_name(buses, routed),
                told_apart.output(routed, buses),
                options,
            )
        } else {
            fixed_output(MASTER, told_apart.master())
        };
        let input = level_input(
            move |volume| Message::SetTrackVolumeLive {
                id: id.to_string(),
                volume,
            },
            Message::CommitTrackVolume,
        );
        vec![
            title(&t.display_name, None, selected),
            buttons_row(vec![
                msr_button(
                    MsrKind::Mute,
                    t.muted,
                    Some(Message::ToggleMute { id: id.to_string() }),
                )
                .into(),
                msr_button(
                    MsrKind::Solo,
                    t.soloed,
                    Some(Message::ToggleSolo { id: id.to_string() }),
                )
                .into(),
            ]),
            knob_slot(
                studio_pan_knob(
                    t.pan,
                    move |pan| Message::SetTrackPanLive {
                        id: id.to_string(),
                        pan,
                    },
                    Message::CommitTrackVolume,
                )
                .keys(STRIP_SLIDER_KEYS)
                .into(),
            ),
            fader_slot(
                squeezed,
                fader_meters(t.volume, STEREO_AT_REST.to_vec(), Some(input.clone())),
            ),
            db_field(strip_db(t.volume), typed_level, &input),
            output_row(Some(output)),
        ]
    });
    let frame = strip_frame(body, STRIP_WIDTH, accent, selected);
    let selectable = by_keys(tap(
        frame,
        vec![Message::SelectTrack { id: id.to_string() }],
        None,
    ));
    let (current_color_value, auto_color) = colour_menu(t);
    let menu = strip_track_menu(&TrackMenu {
        is_vocal: !t.is_backing(),
        is_original: t.is_reference(),
        current_color_value,
        auto_color,
        ..TrackMenu::default()
    });
    PopupMenu::with_menu(
        selectable,
        menu,
        move |action| Message::TrackMenu {
            id: id.to_string(),
            action,
        },
        Opens::AtSecondaryPress,
    )
    .on_open(vec![Message::SelectTrackForMenu { id: id.to_string() }])
    .into()
}

/// `_BusChannel`: an FX bus's strip — select (opens its FX in the
/// inspector), mute/solo, pan, fader, output routing; rename and delete on
/// a right click, at the click (anchored below this full-height strip, the
/// menu opened at the bottom of the mixer).
fn bus_channel<'a>(
    b: &'a FxBus,
    selected: bool,
    buses: &'a [Arc<FxBus>],
    told_apart: Rc<BusSubtitles>,
) -> Element<'a, Message> {
    let id = b.id.as_str();
    let body = strip_body(move |squeezed| {
        let mut options = vec![MenuItem::new(
            MASTER,
            vec![Message::SetBusOutput {
                id: id.to_string(),
                output_bus_id: None,
            }],
        )
        .subtitle(told_apart.master())
        .selected(b.output_bus_id.is_none())];
        // Not itself, nor a bus that reaches it: a feedback loop the
        // output would refuse.
        for other in buses
            .iter()
            .filter(|o| !bus_route_would_cycle(buses, &b.id, &o.id))
        {
            options.push(
                MenuItem::new(
                    other.name.clone(),
                    vec![Message::SetBusOutput {
                        id: id.to_string(),
                        output_bus_id: Some(other.id.clone()),
                    }],
                )
                .subtitle(told_apart.get(other))
                .selected(b.output_bus_id.as_deref() == Some(other.id.as_str())),
            );
        }
        let input = level_input(
            move |volume| Message::SetBusVolumeLive {
                id: id.to_string(),
                volume,
            },
            Message::CommitFx,
        );
        vec![
            title(&b.name, told_apart.get(b).as_deref(), selected),
            buttons_row(vec![
                msr_button(
                    MsrKind::Mute,
                    b.muted,
                    Some(Message::ToggleBusMute { id: id.to_string() }),
                )
                .into(),
                msr_button(
                    MsrKind::Solo,
                    b.soloed,
                    Some(Message::ToggleBusSolo { id: id.to_string() }),
                )
                .into(),
            ]),
            knob_slot(
                studio_pan_knob(
                    b.pan,
                    move |pan| Message::SetBusPanLive {
                        id: id.to_string(),
                        pan,
                    },
                    Message::CommitFx,
                )
                .keys(STRIP_SLIDER_KEYS)
                .into(),
            ),
            fader_slot(
                squeezed,
                fader_meters(b.volume, STEREO_AT_REST.to_vec(), Some(input.clone())),
            ),
            db_field(strip_db(b.volume), typed_level, &input),
            output_row(Some(route_popup(
                bus_name(buses, b.output_bus_id.as_deref()),
                told_apart.output(b.output_bus_id.as_deref(), buses),
                options,
            ))),
        ]
    });
    let frame = strip_frame(body, STRIP_WIDTH, bus_accent(b), selected);
    let selectable = by_keys(tap(
        frame,
        vec![Message::SelectBus { id: id.to_string() }],
        None,
    ));
    // The bus lane's menu: its colour, Rename, Duplicate and Delete. The
    // strip offered Rename and Delete alone.
    let menu = bus_context_menu(&BusMenu {
        current_color_value: b.color_value,
        default_color: bus_auto_color(b),
    });
    PopupMenu::with_menu(
        selectable,
        menu,
        move |action| Message::BusMenu {
            id: id.to_string(),
            action,
        },
        Opens::AtSecondaryPress,
    )
    .on_open(vec![Message::SelectBus { id: id.to_string() }])
    .into()
}

/// The add-bus tile that adds a new FX bus to the mixer: 40 px wide,
/// radius 6, a dashed `GRID_STRONG` outline, a plus over "Bus" in
/// `TEXT_FAINT` (`TEXT_SECONDARY` under the pointer).
fn add_bus_tile<'a>() -> Element<'a, Message> {
    let face = column![
        line_icon_inherit(glyphs::PLUS, 12.0),
        studio_text(ADD_BUS_LABEL)
            .size(type_scale::AXIS)
            .line_height(iced::Pixels(14.0)),
    ]
    .spacing(4)
    .align_x(Horizontal::Center);
    let tile = stack![
        canvas_widget(DashedOutline)
            .width(Length::Fill)
            .height(Length::Fill),
        container(face).center(Length::Fill),
    ];
    let target = button(tile)
        .padding(0)
        .width(ADD_BUS_WIDTH)
        .height(Length::Fill)
        .style(|_, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: hovered.then_some(Background::Color(alpha(Studio::HOVER, 0.5))),
                text_color: if hovered {
                    Studio::TEXT_SECONDARY
                } else {
                    Studio::TEXT_FAINT
                },
                border: Border {
                    radius: radius::WELL.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            }
        })
        .on_press(Message::CreateBus);
    labelled(material_tooltip(target, "Add a bus", 6.0), "Add a bus")
}

/// The add-bus tile's dashed outline (`1px dashed #34343D`, radius 6).
struct DashedOutline;

impl canvas::Program<Message> for DashedOutline {
    type State = KeyedCache<()>;

    fn draw(
        &self,
        cache: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        vec![cache.draw(renderer, bounds.size(), (), |frame| {
            frame.stroke(
                &Path::rounded_rectangle(
                    Point::new(0.5, 0.5),
                    Size::new(bounds.width - 1.0, bounds.height - 1.0),
                    Radius::from(radius::WELL - 0.5),
                ),
                Stroke {
                    line_dash: canvas::LineDash {
                        segments: &[3.0, 3.0],
                        offset: 0,
                    },
                    ..Stroke::default()
                        .with_color(Studio::GRID_STRONG)
                        .with_width(1.0)
                },
            );
        })]
    }
}

/// `_MasterChannel`: like a take's strip but it controls the overall
/// output gain (no mute/solo, no pan, no delete); 104 px wide, the master's
/// colour cap, its output the stereo out.
fn master_channel<'a>(value: f64) -> Element<'a, Message> {
    let body = strip_body(move |squeezed| {
        let input = level_input(
            |gain| Message::SetMasterVolumeLive { gain },
            Message::CommitMasterVolume,
        );
        vec![
            title("Master", None, false),
            // Where the M/S row and the pan knob sit on a take's strip, so
            // the fader lines up with the channels' faders.
            Space::new().height(BUTTONS_AND_KNOB).into(),
            fader_slot(
                squeezed,
                fader_meters(value, STEREO_AT_REST.to_vec(), Some(input.clone())),
            ),
            db_field(strip_db(value), typed_level, &input),
            output_row(Some(fixed_output(STEREO_OUT, None))),
        ]
    });
    let frame = strip_frame(body, MASTER_STRIP_WIDTH, Studio::TRACK_MASTER, false);
    by_keys(stop(frame).rests())
}

/// The master's destination.
pub const STEREO_OUT: &str = "Stereo Out";

/// The record-gain fader's position for a record gain (dB).
pub fn record_gain_position(db: f64) -> f64 {
    let (min, max) = (
        AppSettingsService::RECORD_GAIN_MIN_DB,
        AppSettingsService::RECORD_GAIN_MAX_DB,
    );
    ((db - min) / (max - min)).clamp(0.0, 1.0)
}

/// The record gain (dB) at a record-gain fader position.
pub fn record_gain_at(position: f64) -> f64 {
    let (min, max) = (
        AppSettingsService::RECORD_GAIN_MIN_DB,
        AppSettingsService::RECORD_GAIN_MAX_DB,
    );
    min + position * (max - min)
}

/// The monitor knob's readout: "spkr" while locked, "off" at nothing, else
/// the percentage.
pub fn monitor_readout(mic: &MicInput) -> String {
    if !mic.monitor_allowed {
        "spkr".to_string()
    } else if mic.monitor_gain <= 0.001 {
        "off".to_string()
    } else {
        format!("{}%", (mic.monitor_gain * 100.0).round() as i64)
    }
}

/// Why the monitor is locked, and where to unlock it when it can be: none
/// while it is allowed.
pub fn monitor_lock_message(mic: &MicInput) -> Option<&'static str> {
    if mic.monitor_allowed {
        None
    } else if mic.suggest_headphones_mark {
        Some(
            "Hearing yourself is off here so speakers can\u{2019}t feed back. Listening on \
             headphones? Turn on \u{201c}Headphones only\u{201d} in Settings.",
        )
    } else {
        Some("Hearing yourself is off on this output so speakers can\u{2019}t feed back.")
    }
}

/// The monitor knob's tooltip's first line while it is allowed (the
/// second says a double click resets it).
pub const MONITOR_TIP: &str = "Monitor level";

/// The input strip's R: a take to start, or the one in flight to stop.
pub const RECORD_TIP: &str = "Record";
pub const STOP_RECORDING_TIP: &str = "Stop recording";

/// The input strip's I, as the transport's toggle of it is called.
pub const INPUT_MONITOR_TIP: &str = "Input monitoring";

/// The input strip's fader's tooltip's first line: how loud the voice
/// records.
pub const RECORD_GAIN_TIP: &str = "Record gain";

/// `_MicInputChannel`, the input strip (72 px, the record colour's cap):
/// R starts a take (or ends the one in flight, lit while it is) and I arms
/// input monitoring (the meter goes live), as the toolbar's Record and
/// input monitoring do; the knob sets how loud you hear yourself (0 = off;
/// locked on a speaker, where it would feed back); the fader sets how loud
/// the voice records (a double click puts it back at the +12 dB a new
/// library starts with), its meter the live input; the dB field reads the
/// record gain.
fn input_channel<'a>(mic: MicInput) -> Element<'a, Message> {
    let body = strip_body(move |squeezed| {
        let input = FaderInput {
            on_changed: Rc::new(|p| Message::SetRecordGainDbLive {
                db: record_gain_at(p),
            }),
            on_change_end: Message::CommitAudioGains,
            // Back to the gain a new library starts with: 0 dB is the bottom
            // of its travel, and read as off.
            reset: record_gain_position(AppSettingsService::DEFAULT_RECORD_GAIN_DB),
            next: record_gain_step,
            tip: RECORD_GAIN_TIP,
            types: Ask::default(),
        };
        let knob = level_knob(
            if mic.monitor_allowed {
                mic.monitor_gain
            } else {
                0.0
            },
            monitor_readout(&mic),
            mic.monitor_allowed,
        );
        // A locked monitor says why, and where to unlock it when it can be;
        // one that is not says what it is and that a double click resets
        // it, as every resettable control says it.
        let knob: Element<'a, Message> = match monitor_lock_message(&mic) {
            // Material's tooltip prefers below.
            Some(why) => material_tooltip(knob, why, 0.0).max_width(280.0).into(),
            None => material_tooltip(
                knob,
                with_reset_and_keys(MONITOR_TIP, STRIP_SLIDER_KEYS),
                0.0,
            )
            .with_ring(MONITOR_TIP)
            .into(),
        };
        vec![
            title("Input", None, false),
            buttons_row(vec![
                // R and I say what they do, as M and S do: "I" is not
                // self-explanatory, and R starts or stops a take.
                msr_button(
                    MsrKind::Record,
                    mic.taking,
                    Some(if mic.taking {
                        Message::StopRecording
                    } else {
                        Message::StartRecording
                    }),
                )
                .tip(if mic.taking {
                    STOP_RECORDING_TIP
                } else {
                    RECORD_TIP
                })
                .into(),
                // Lit as solo is (`WARN`) while the mic is armed.
                msr_button(
                    MsrKind::Solo,
                    mic.monitoring,
                    Some(Message::ToggleInputMonitor),
                )
                .label("I")
                .tip(INPUT_MONITOR_TIP)
                .into(),
            ]),
            knob_slot(knob),
            fader_slot(
                squeezed,
                fader_meters(
                    record_gain_position(mic.record_gain_db),
                    vec![mic.input_level as f32],
                    Some(input.clone()),
                ),
            ),
            db_field(
                record_gain_label(mic.record_gain_db),
                typed_record_gain,
                &input,
            ),
            output_row(None),
        ]
    });
    let frame = strip_frame(body, INPUT_STRIP_WIDTH, Studio::RECORD, false);
    by_keys(stop(frame).rests())
}

// ------------------------------------------------------------- level knob

/// How many pixels of horizontal drag sweep the monitor knob over its whole
/// range.
pub const LEVEL_DRAG_PIXELS: f64 = 160.0;

/// How far a key turns the monitor knob, fine and coarse: what it reads as 1 %
/// and 10 %.
const MONITOR_STEPS: (f64, f64) = (0.01, 0.1);

/// The level a drag reaches from `from` after a horizontal move of `dx`.
pub fn level_after_drag(from: f64, dx: f64) -> f64 {
    (from + dx / LEVEL_DRAG_PIXELS).clamp(0.0, 1.0)
}

/// The input strip's monitor knob: the pan knob's look (`DESIGN.md`, Pan
/// knob: a 270° track, a 6.5 px cap with its pointer) for a level from 0
/// to 1, its value arc from the start of the track; its reading under it
/// at 10 px. Drag sideways to set it (the release commits the audio
/// gains); a double click puts it back where it starts, off, and commits
/// that, as the pan knob's re-centers and the faders go back to 0 dB (it had
/// none); disabled, it is drawn at 35 % and takes no input.
fn level_knob<'a>(value: f64, readout: String, enabled: bool) -> Element<'a, Message> {
    let knob = each(
        canvas_widget(LevelKnob {
            value: value.clamp(0.0, 1.0),
            enabled,
        })
        .width(PAN_KNOB_SIZE)
        .height(PAN_KNOB_SIZE),
    );
    let knob: Element<'a, Message> = if enabled {
        let set = |gain| Message::SetMonitorGainLive { gain };
        let steps = Steps::even(value.clamp(0.0, 1.0), (0.0, 1.0), MONITOR_STEPS, set)
            .on_end(Message::CommitAudioGains);
        stop(knob).steps(steps).into()
    } else {
        opacity_layer(0.35, knob).into()
    };
    column![
        knob,
        Space::new().height(2),
        studio_text(readout)
            .size(type_scale::AXIS)
            .tabular()
            .color(if enabled {
                Studio::TEXT_FAINT
            } else {
                Studio::TEXT_DISABLED
            })
            .width(PAN_KNOB_SIZE + 8.0)
            .align_x(Horizontal::Center),
    ]
    .align_x(Horizontal::Center)
    .into()
}

struct LevelKnob {
    value: f64,
    enabled: bool,
}

/// A knob drag.
#[derive(Debug, Default)]
struct KnobDrag {
    /// The level when it was pressed, and where its drag counts from: the
    /// press, then what [`drag_from`] says.
    from: Option<(f32, f64)>,
    moved: bool,
    /// Where the press went down, and whether it has travelled since, so
    /// it is no click.
    at: Option<Point>,
    dragged: bool,
    /// Whether it is a double click's second, if it does not travel.
    second: bool,
    /// The last click's release: where and when (for a double click).
    last_click: Option<(Point, Instant)>,
}

impl canvas::Program<Vec<Message>> for LevelKnob {
    type State = Drawn<KnobDrag, f64>;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Vec<Message>>> {
        if !self.enabled {
            return None;
        }
        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let p = cursor.position_over(bounds)?;
                let now = tap_time();
                let second = state
                    .last_click
                    .take()
                    .is_some_and(|(at, up)| is_reset(at, up, p, now));
                **state = KnobDrag {
                    from: Some((p.x, self.value)),
                    moved: false,
                    at: Some(p),
                    dragged: false,
                    second,
                    last_click: None,
                };
                Some(canvas::Action::capture())
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let (mut x, from) = state.from?;
                let p = pointer(cursor)?;
                if !state.dragged {
                    let Some(start) = drag_from(state.at?, p) else {
                        // Still a click.
                        return Some(canvas::Action::capture());
                    };
                    x = start.x;
                    state.from = Some((x, from));
                    state.dragged = true;
                }
                state.moved = true;
                let gain = level_after_drag(from, f64::from(p.x - x));
                let set = vec![Message::SetMonitorGainLive { gain }];
                Some(canvas::Action::publish(set).and_capture())
            }
            // The mixer stands still while it is held, as for a pan knob.
            canvas::Event::Mouse(mouse::Event::WheelScrolled { .. }) => {
                state.from.map(|_| canvas::Action::capture())
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.from.take()?;
                let second = state.second && !state.dragged;
                state.last_click = state
                    .at
                    .take()
                    .filter(|_| !state.dragged && !second)
                    .map(|at| (at, tap_time()));
                let released = Released {
                    changed: state.moved,
                    second,
                };
                let reset = Message::SetMonitorGainLive {
                    gain: AppSettingsService::DEFAULT_MONITOR_GAIN,
                };
                let messages = released.messages(Some(reset), Message::CommitAudioGains);
                Some(canvas::Action::publish(messages).and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        use iced::widget::canvas::path::Arc;
        use iced::Radians;
        vec![state
            .cache
            .draw(renderer, bounds.size(), self.value, |frame| {
                let unit = bounds.width.min(bounds.height) / 26.0;
                let c = Point::new(bounds.width / 2.0, bounds.height / 2.0);
                let arc = |from: f32, to: f32| {
                    Path::new(|b| {
                        b.arc(Arc {
                            center: c,
                            radius: 10.0 * unit,
                            start_angle: Radians(from),
                            end_angle: Radians(to),
                        });
                    })
                };
                let line = |color: Color, width: f32| {
                    Stroke::default()
                        .with_color(color)
                        .with_width(width * unit)
                        .with_line_cap(LineCap::Round)
                };
                // Angles from the +x axis, clockwise on screen: the top is -90°.
                let top = -std::f32::consts::FRAC_PI_2;
                let sweep = 0.75 * std::f32::consts::PI;
                let start = top - sweep;
                frame.stroke(&arc(start, top + sweep), line(Studio::CONTROL_ACTIVE, 2.2));
                let value = self.value as f32;
                let to = start + value * 2.0 * sweep;
                if value >= 0.005 {
                    frame.stroke(&arc(start, to), line(Studio::TEXT_SECONDARY, 2.2));
                }
                let cap = Path::circle(c, 6.5 * unit);
                frame.fill(&cap, Color::from_rgb8(0x20, 0x20, 0x26));
                frame.stroke(
                    &cap,
                    Stroke::default()
                        .with_color(Studio::SEGMENT_SELECTED)
                        .with_width(unit),
                );
                let dir = iced::Vector::new(to.cos(), to.sin());
                frame.stroke(
                    &Path::line(c, c + dir * (5.5 * unit)),
                    line(Studio::TEXT_PRIMARY, 1.6),
                );
            })]
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if self.enabled && (state.from.is_some() || cursor.is_over(bounds)) {
            mouse::Interaction::ResizingHorizontally
        } else {
            mouse::Interaction::default()
        }
    }
}

// ------------------------------------------------------------------ fader

/// The fader's travel inset at each end: the cap's half height, so the
/// cap's centre runs the travel.
pub const FADER_PAD: f32 = FADER_CAP.height / 2.0;

/// The level a vertical fader `height` tall reads at `dy` from its top.
/// The span is at least 1 px: laid out below 2 × the pad (the master strip
/// squeezed to the minimum dock height), a span under 1 would have flipped
/// the clamp's bounds (Dart's clamp threw there).
pub fn vertical_fader_value(dy: f32, height: f32) -> f64 {
    let pad = f64::from(FADER_PAD);
    let span = (f64::from(height) - 2.0 * pad).max(1.0);
    (1.0 - (f64::from(dy) - pad) / span).clamp(0.0, 1.0)
}

/// Where a vertical fader `height` tall draws its cap's centre for `value`,
/// from its top: the inverse of [`vertical_fader_value`].
pub fn vertical_fader_y(value: f64, height: f32) -> f32 {
    let span = (height - 2.0 * FADER_PAD).max(1.0);
    FADER_PAD + (1.0 - value.clamp(0.0, 1.0) as f32) * span
}

/// How far past the cap's edge a press still takes the cap.
const CAP_GRAB_SLACK: f32 = 2.0;

/// Where a press at `dy` from the top of a fader `height` tall, at `value`,
/// takes hold: on the cap, how far below its centre (so the level follows
/// the pointer's moves from there, and the press alone moves nothing);
/// elsewhere `None`, and the press sets the level where it lands. (A press
/// anywhere on the cap jumped the level by the press's distance from its
/// centre: −7.1 dB read −6.8, then −7.4.)
pub fn cap_grab(dy: f32, value: f64, height: f32) -> Option<f32> {
    let off = dy - vertical_fader_y(value, height);
    (off.abs() <= FADER_CAP.height / 2.0 + CAP_GRAB_SLACK).then_some(off)
}

/// A console-style vertical volume fader (`controls::draw_fader`: a 3 px
/// slot, scale ticks, the 21 × 12 cap) and its meters
/// (`controls::draw_meter`). Drag up for louder, down for quieter; the
/// whole column, meters included, takes the pointer.
///
/// It takes its pointer on contact. A press on the cap holds it where it
/// was grabbed ([`cap_grab`]); a press elsewhere sets the level there at
/// once. Every move while held sets the level from the pointer's y, once it
/// is no click ([`drag_from`]); the release saves it, once, if the press
/// moved it. A double click resets it
/// (a level to 0 dB, the record gain to where a new library starts it) and
/// saves that, as its second press is let go where it came down
/// ([`is_reset`]), as the pan knob's re-centers the pan.
struct VerticalFader<'a> {
    value: f64,
    /// Each meter's level (0 to 1), left to right.
    meters: Vec<f32>,
    /// What it reports; none when disabled (`IgnorePointer`).
    input: Option<FaderInput<'a>>,
}

#[derive(Clone)]
struct FaderInput<'a> {
    on_changed: Rc<dyn Fn(f64) -> Message + 'a>,
    on_change_end: Message,
    /// The position a double click resets to: 0 dB for a level, the
    /// record gain a new library starts with for the Input's.
    reset: f64,
    /// Where a key takes the position it is at while it has the keyboard's
    /// ring (`focus_ring`).
    next: fn(f64, Step) -> f64,
    /// What it sets, its tooltip's first line (the reset said after).
    tip: &'static str,
    /// Return's, which its dB field takes up.
    types: Ask,
}

/// A press in flight.
#[derive(Debug, Clone, Copy)]
struct Held {
    /// Where it went down.
    at: Point,
    /// How far below the cap's centre it holds the cap: 0 off the cap, and
    /// the pixels its drag counts from more ([`drag_from`]).
    grab: f32,
    /// Whether it has moved the level, and so owes the save.
    changed: bool,
    /// Whether it has travelled, so it is no click.
    dragged: bool,
    /// Whether it is a double click's second, if it does not travel.
    second: bool,
}

#[derive(Default)]
struct FaderState {
    held: Option<Held>,
    /// The last click's release: where and when (for a double click).
    last_click: Option<(Point, Instant)>,
    cache: KeyedCache<(u64, Vec<u32>, u32, u32)>,
}

#[cfg(test)]
thread_local! {
    /// How many times a fader recorded its drawing (its cache missed).
    static FADER_DRAWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn fader_draws() -> usize {
    FADER_DRAWS.with(std::cell::Cell::get)
}

impl canvas::Program<Vec<Message>> for VerticalFader<'_> {
    type State = FaderState;

    fn update(
        &self,
        state: &mut FaderState,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Vec<Message>>> {
        let input = self.input.as_ref()?;
        let h = bounds.height;
        let set =
            |level: f64| canvas::Action::publish(vec![(input.on_changed)(level)]).and_capture();
        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let p = cursor.position_over(bounds)?;
                let dy = p.y - bounds.y;
                let now = tap_time();
                let second = state
                    .last_click
                    .take()
                    .is_some_and(|(at, up)| is_reset(at, up, p, now));
                let (level, grab) = match cap_grab(dy, self.value, h) {
                    Some(grab) => (None, grab),
                    None => (Some(vertical_fader_value(dy, h)), 0.0),
                };
                state.held = Some(Held {
                    at: p,
                    grab,
                    changed: level.is_some(),
                    dragged: false,
                    second,
                });
                Some(level.map_or_else(canvas::Action::capture, set))
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let held = state.held.as_mut()?;
                let p = pointer(cursor)?;
                if !held.dragged {
                    let Some(start) = drag_from(held.at, p) else {
                        // Still a click.
                        return Some(canvas::Action::capture());
                    };
                    held.grab += start.y - held.at.y;
                    held.dragged = true;
                }
                if !held.changed && p.y == held.at.y {
                    // Across the cap only: the level stays.
                    return Some(canvas::Action::capture());
                }
                held.changed = true;
                Some(set(vertical_fader_value(p.y - bounds.y - held.grab, h)))
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let held = state.held.take()?;
                let second = held.second && !held.dragged;
                state.last_click = (!held.dragged && !second).then(|| (held.at, tap_time()));
                let released = Released {
                    changed: held.changed,
                    second,
                };
                let reset = (input.on_changed)(input.reset);
                let messages = released.messages(Some(reset), input.on_change_end.clone());
                Some(canvas::Action::publish(messages).and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &FaderState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        let key = (
            self.value.to_bits(),
            self.meters.iter().map(|m| m.to_bits()).collect(),
            size.width.to_bits(),
            size.height.to_bits(),
        );
        vec![state.cache.draw(renderer, size, key, |frame| {
            #[cfg(test)]
            FADER_DRAWS.with(|n| n.set(n.get() + 1));
            draw_fader(
                frame,
                Rectangle::new(Point::ORIGIN, Size::new(FADER_WIDTH, size.height)),
                self.value as f32,
                &FADER_TICKS,
            );
            for (i, level) in self.meters.iter().enumerate() {
                let x = FADER_WIDTH + FADER_METER_GAP + i as f32 * (METER_WIDTH + METER_GAP);
                draw_meter(
                    frame,
                    Rectangle::new(Point::new(x, 0.0), Size::new(METER_WIDTH, size.height)),
                    *level,
                );
            }
        })]
    }

    fn mouse_interaction(
        &self,
        _state: &FaderState,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if self.input.is_some() && cursor.is_over(bounds) {
            mouse::Interaction::ResizingVertically
        } else {
            mouse::Interaction::default()
        }
    }
}
