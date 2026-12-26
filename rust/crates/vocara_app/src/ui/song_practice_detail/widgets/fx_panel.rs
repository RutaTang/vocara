//! Port of `ui/song_practice_detail/widgets/fx_panel.dart`: the FX detail
//! for the selected vocal take or FX bus — the preset pop-up, then the
//! insert chain (equalizer with its analyzer, compressor with its
//! gain-reduction reading, de-esser, gate, delay, saturation, doubler,
//! limiter, reverb), each insert an effect module with a drag handle and a
//! power button that collapses it to its header when off, reordered by
//! dragging the handles.
//!
//! Drawn as `DESIGN.md`'s effect module and the approved workspace mockup
//! draw it: a 24 px header (the handle's dots, the power button, the name
//! in 12 px medium, a right-aligned 11 px `TEXT_FAINT` badge: "4 bands",
//! "GR −2.1 dB", "Bypassed"), then its parameter rows (`controls::
//! parameter_row`: a 62 px label, a thin slider, a 54 px tabular value);
//! 8 / 14 / 12 px of padding and a hairline under each module. A bypassed
//! module is its header alone, at 55 %. The EQ graph is a 92 px well with
//! its decade lines, the 0 dB line, the curve over a soft fill, its band
//! nodes and its axis labels, the live analyzer drawn faintly behind.
//!
//! # Plain data in, messages out
//!
//! The Dart panel read the view model. Here it takes what it shows
//! ([`FxPanel`]: the target's id and chain, the EQ's input column under the
//! playhead, the compressor's gain reduction) and reports a [`Message`] per
//! view-model call the Dart panel made, which the screen routes to the same
//! method:
//!
//! | Message | Dart call |
//! |---|---|
//! | [`Message::SetTrackFxLive`] | `vm.mixer.setTrackFxLive(track.id, fx)` |
//! | [`Message::SetBusFxLive`] | `vm.mixer.setBusFxLive(bus.id, fx)` |
//! | [`Message::CommitFx`] | `vm.commitFx()` |
//! | [`Message::ReorderTrackInserts`] | `vm.mixer.reorderTrackInserts(track.id, order)` |
//! | [`Message::ReorderBusInserts`] | `vm.mixer.reorderBusInserts(bus.id, order)` |
//! | [`Message::KeepChain`], [`Message::KeepSpace`] | none: a preset replaced the chain for good |
//!
//! A committed edit (a power button, a preset) reports its live edit and
//! then `CommitFx`, as `_setFx(fx, commit: true)` called both; a slider or
//! EQ drag reports live edits on every move and `CommitFx` once on release;
//! a wheel Q edit commits 400 ms after its last tick.
//!
//! The panel keys itself by its target, so another take or bus gets fresh
//! state (the analyzer's smoothed spectrum, a held slider), as Dart's
//! `FxPanel(key: ValueKey(id))` did.
//!
//! A trackpad's two-finger swipe reached Flutter as a pan-zoom gesture,
//! which the sliders' and the EQ's drags (`kPointerDragDevices`) left to
//! the panel's scroll; iced hands it over as wheel events with its phases
//! (`widgets::pan_zoom`): the sliders take no wheel event, and the EQ sets
//! a band's Q on a scroll signal only (a mouse wheel's, or a precise
//! device's without phases), never on a swipe or the momentum after it.
//!
//! # Differences from Flutter
//!
//! - Unmounting mid-gesture: Dart committed a slider or EQ drag in flight,
//!   and flushed a wheel Q edit still inside its debounce, when the panel
//!   was disposed (the selection changed, the inspector collapsed). iced has
//!   no disposal callback; the release that ends a drag still reaches a
//!   panel that is shown, and a panel the screen stops showing mid-drag or
//!   inside the debounce owes `CommitFx` to the screen (which can always
//!   commit when it changes the selection: the live edit is already in the
//!   model).
//! - The pointer: no pointer cancel or second finger reaches a desktop
//!   mouse control, so those Dart cases have no counterpart.
//! - The gain-reduction meter's reading is the one the host passed at its
//!   last view (Dart polled the engine itself); the meter keeps Dart's 50 ms
//!   poll cadence, peak falloff and idle stop over it. It reads in the
//!   compressor's badge, a short bar before it.
//! - A reorder reaches the model (and so the engine's chain) at the drop,
//!   250 ms before Flutter's did: `SliverReorderableList` called
//!   `onReorder` only once the dropped card had glided in (`_dropCompleted`,
//!   when its proxy's 250 ms animation ran back), and anything in between
//!   dropped it unreported. Waiting as it did would port those lost edits
//!   (see `chain`); the cards still slide and land as Flutter's did.

mod chain;
pub mod eq;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use iced::alignment::Vertical;
use iced::border::Radius;
use iced::widget::canvas::{self, Frame, Geometry, Path};
use iced::widget::{
    canvas as canvas_widget, column, container, pin, responsive, row, stack, Column, Space,
};
use iced::{
    mouse, window, Color, Element, Length, Padding, Point, Rectangle, Renderer, Size, Theme,
};
use vocara_model::models::audio_fx::{
    CompSettings, DeEsserSettings, DelaySettings, DoublerSettings, EqBand, FxKind, GateSettings,
    LimiterSettings, ReverbSettings, SaturationSettings, TrackFx,
};
use vocara_model::models::fx_presets::FxPresets;

pub use eq::EqInput;

use self::chain::InsertChain;
use self::eq::{EqGraph, EQ_HEIGHT};
use super::mixer_shared::{keyed_row, popup_face, tap, MenuItem, Opens, PopupMenu};
use crate::ui::core::theme::{self, font, type_scale, Studio};
use crate::ui::core::widgets::animated::{animated_container, Decoration};
use crate::ui::core::widgets::controls::{
    draw_thin_slider, parameter_row, parameter_row_of, parameter_value, power_colors,
    thin_slider_knob_x, thin_slider_value, with_keys_hint, with_reset_and_keys, SliderGrip, KNOB,
    KNOB_GRAB_SLACK, POWER_SIZE, SLIDER_FILL,
};
use crate::ui::core::widgets::each::each;
use crate::ui::core::widgets::fading_scrollbar::{no_scrollbar, scrollable, Fading};
use crate::ui::core::widgets::focus_ring::{stop, Steps};
use crate::ui::core::widgets::focus_traversal::column_of;
use crate::ui::core::widgets::gesture::pointer;
use crate::ui::core::widgets::line_icon::{glyphs, line_icon};
use crate::ui::core::widgets::material_tooltip::material_tooltip;
use crate::ui::core::widgets::opacity_layer::opacity_layer;
use crate::ui::core::widgets::painter::KeyedCache;
use crate::ui::core::widgets::studio_controls::minus_sign;
use crate::ui::core::widgets::studio_text::studio_text;
use crate::ui::core::widgets::typed_value::{decibels, number, typed_value, Ask};
use crate::util::to_string_as_fixed;

/// The hairline under the preset row (`#222228`, the inspector's).
const BLOCK_LINE: Color = Color::from_rgb8(0x22, 0x22, 0x28);
/// The hairline under each module (`#1F1F25`).
pub const MODULE_LINE: Color = Color::from_rgb8(0x1F, 0x1F, 0x25);
/// The handle's dots (`#4A4A54`).
const HANDLE_DOT: Color = Color::from_rgb8(0x4A, 0x4A, 0x54);
/// A bypassed module's opacity.
pub const BYPASSED_OPACITY: f32 = 0.55;

/// A module's padding: 8 above, 14 at the sides, 12 below.
pub const MODULE_PADDING: Padding = Padding {
    top: 8.0,
    right: 14.0,
    bottom: 12.0,
    left: 14.0,
};
/// A module's header row.
pub const MODULE_HEADER: f32 = 24.0;
/// The gap above the EQ's well, and above the parameter rows.
pub const EQ_GAP: f32 = 6.0;
pub const PARAMS_GAP: f32 = 4.0;

/// What the panel edits: exactly one of a vocal take's insert chain or an FX
/// bus's chain.
#[derive(Debug, Clone, Copy)]
pub enum FxTarget<'a> {
    /// A take: its id and `track.fx` (`None`: no FX yet — the flat chain).
    Track {
        id: &'a str,
        fx: Option<&'a TrackFx>,
    },
    /// A bus: its id and `bus.fx`.
    Bus { id: &'a str, fx: &'a TrackFx },
}

impl<'a> FxTarget<'a> {
    pub fn id(&self) -> &'a str {
        match *self {
            FxTarget::Track { id, .. } | FxTarget::Bus { id, .. } => id,
        }
    }

    pub fn is_bus(&self) -> bool {
        matches!(self, FxTarget::Bus { .. })
    }

    /// `_fx`: the chain shown (a take with none shows the flat chain).
    pub fn fx(&self) -> TrackFx {
        match *self {
            FxTarget::Track { fx, .. } => fx.cloned().unwrap_or_else(TrackFx::flat),
            FxTarget::Bus { fx, .. } => fx.clone(),
        }
    }
}

/// The panel's data (the Dart widget's `track` / `bus`, and what it read
/// from the view model).
#[derive(Debug, Clone, Copy)]
pub struct FxPanel<'a> {
    pub target: FxTarget<'a>,
    /// The pre-EQ input spectrum column under the playhead, for the EQ's
    /// analyzer: `vm.analysis.eqInputColumn(track.id)`. Only a take has
    /// one — a bus is a sum of routed tracks, so it shows the response curve
    /// alone, and this is ignored for a bus.
    pub eq_input: Option<EqInput<'a>>,
    /// The compressor's current gain reduction (dB, >= 0), for its meter:
    /// `vm.mixer.gainReductionDb(track.id)` for a take,
    /// `vm.mixer.busGainReductionDb(bus.id)` for a bus.
    pub gain_reduction_db: f64,
    /// The insert chain scrolls by itself, with a bar, in the room the panel
    /// is given; else the panel is as tall as the whole chain, in a strip
    /// that scrolls.
    pub chain_scrolls: bool,
    /// The target's chains and reverbs of the user's own that a preset or a
    /// space replaced (`vm.mixer.keptChains(id)`, `keptSpaces(id)`): the
    /// menus go back to them.
    pub kept_chains: &'a [TrackFx],
    pub kept_spaces: &'a [ReverbSettings],
}

/// What the panel reports: the view-model calls the Dart panel made (see
/// the module docs).
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// `vm.mixer.setTrackFxLive(id, fx)`.
    SetTrackFxLive { id: String, fx: TrackFx },
    /// `vm.mixer.setBusFxLive(id, fx)`.
    SetBusFxLive { id: String, fx: TrackFx },
    /// `vm.commitFx()`.
    CommitFx,
    /// `vm.mixer.reorderTrackInserts(id, order)`.
    ReorderTrackInserts { id: String, order: Vec<FxKind> },
    /// `vm.mixer.reorderBusInserts(id, order)`.
    ReorderBusInserts { id: String, order: Vec<FxKind> },
    /// A menu is about to replace `fx`, the target's own chain: keep it.
    KeepChain { id: String, fx: TrackFx },
    /// A menu is about to replace `reverb`, the target's own: keep it.
    KeepSpace { id: String, reverb: ReverbSettings },
}

/// `_setFx`'s two routes: the live edit for this target.
#[derive(Debug, Clone)]
struct Setter {
    id: String,
    bus: bool,
}

impl Setter {
    fn live(&self, fx: TrackFx) -> Message {
        if self.bus {
            Message::SetBusFxLive {
                id: self.id.clone(),
                fx,
            }
        } else {
            Message::SetTrackFxLive {
                id: self.id.clone(),
                fx,
            }
        }
    }

    /// `_setFx(fx, commit: true)`: the live edit, then the commit.
    fn committed(&self, fx: TrackFx) -> Vec<Message> {
        vec![self.live(fx), Message::CommitFx]
    }

    fn reorder(&self, order: Vec<FxKind>) -> Message {
        if self.bus {
            Message::ReorderBusInserts {
                id: self.id.clone(),
                order,
            }
        } else {
            Message::ReorderTrackInserts {
                id: self.id.clone(),
                order,
            }
        }
    }
}

/// The target's identity, for keying the panel's state to it.
fn target_key(target: &FxTarget<'_>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    target.is_bus().hash(&mut h);
    target.id().hash(&mut h);
    h.finish()
}

/// The preset the chain is (its tone; the plugin order aside), if any.
pub fn current_preset(fx: &TrackFx) -> Option<&'static str> {
    FxPresets::vocal()
        .into_iter()
        .find(|p| {
            TrackFx {
                order: fx.order.clone(),
                ..p.fx.clone()
            } == *fx
        })
        .map(|p| p.name)
}

/// The Mix a Delay, Saturation or Doubler takes when it is switched on at
/// 0 %: their defaults (Dart's too) mix nothing in, so switching one on
/// changed nothing you could hear. The values sit among the vocal presets'
/// (delay 15–26 %, saturation 25–35 %, doubler 35 %).
pub const AUDIBLE_DELAY_MIX: f64 = 0.2;
pub const AUDIBLE_SATURATION_MIX: f64 = 0.3;
pub const AUDIBLE_DOUBLER_MIX: f64 = 0.35;

/// The Mix an effect keeps as its power button turns it `on`: `audible`
/// for one switched on at 0 %, else its own (a Mix the user set stays).
fn audible_mix(on: bool, mix: f64, audible: f64) -> f64 {
    if on && mix <= 0.0 {
        audible
    } else {
        mix
    }
}

/// The equalizer's badge: its enabled bands ("4 bands", "1 band").
pub fn bands_badge(bands: &[EqBand]) -> String {
    match bands.iter().filter(|b| b.enabled).count() {
        1 => "1 band".to_string(),
        n => format!("{n} bands"),
    }
}

/// A bypassed module's badge.
pub const BYPASSED: &str = "Bypassed";

/// The compressor's badge: "GR −2.1 dB", "GR 0.0 dB", "GR —" with no
/// reading.
pub fn gr_badge(gr: f64) -> String {
    if !gr.is_finite() {
        return "GR \u{2014}".to_string();
    }
    minus_sign(format!("GR {} dB", gr_readout(gr)))
}

impl<'a> FxPanel<'a> {
    /// The panel for `target`, with no input spectrum and no gain reduction,
    /// its chain scrolling by itself.
    pub fn new(target: FxTarget<'a>) -> Self {
        Self {
            target,
            eq_input: None,
            gain_reduction_db: 0.0,
            chain_scrolls: true,
            kept_chains: &[],
            kept_spaces: &[],
        }
    }

    /// The input spectrum the EQ's analyzer draws: a take's column, never
    /// a bus's (`_eqInput`).
    pub fn analyzer_input(&self) -> Option<EqInput<'a>> {
        if self.target.is_bus() {
            None
        } else {
            self.eq_input
        }
    }

    /// The panel: the preset row (under the inspector's identity block),
    /// then the insert chain in a scroll view. Its bar is up at rest: two of
    /// the eight inserts lay below the fold at 900 px with the dock open, and
    /// the last one shown looked like the last there was. In a strip that
    /// scrolls ([`FxPanel::chain_scrolls`]) the chain lies at its full height
    /// instead: cut to a window of its own in there, what was below it had
    /// no bar to reach it by, as two bars would share an edge.
    pub fn view(self) -> Element<'a, Message> {
        let fx = Rc::new(self.target.fx());
        let set = Rc::new(Setter {
            id: self.target.id().to_string(),
            bus: self.target.is_bus(),
        });
        let cards: Vec<(FxKind, Element<'a, Message>)> = fx
            .order
            .iter()
            .map(|&kind| (kind, self.insert_card(kind, &fx, &set)))
            .collect();
        let reorder = Rc::clone(&set);
        // Insert chain — drag a handle to reorder the signal flow; each
        // insert collapses to its header when off.
        let chain = column![
            InsertChain::new(cards, move |order| reorder.reorder(order)),
            Space::new().height(12),
        ]
        .width(Length::Fill);
        // One widget, scrolling or not: the chain keeps its place, and a
        // slider its drag, as the strip's height changes which it is.
        let (list, height): (Element<'a, Message>, Length) = if self.chain_scrolls {
            let list = scrollable(chain)
                .fading()
                .always_shown()
                .width(Length::Fill)
                .height(Length::Fill);
            (list.into(), Length::Fill)
        } else {
            let list = no_scrollbar(scrollable(chain)).width(Length::Fill);
            (list.into(), Length::Shrink)
        };
        let panel = column![preset_row(&fx, &set, self.kept_chains), list]
            .width(Length::Fill)
            .height(height);
        keyed_row()
            .push(target_key(&self.target), panel)
            .height(height)
            .into()
    }

    /// One insert's module in the chain: a header (drag handle, power,
    /// name, badge) plus, when enabled, the plugin's editor. Opaque in the
    /// panel colour, so a dragged module fully occludes the others.
    fn insert_card(
        &self,
        kind: FxKind,
        fx: &Rc<TrackFx>,
        set: &Rc<Setter>,
    ) -> Element<'a, Message> {
        let f = fx.as_ref();
        // A param slider over `fx`, its change built by `with`; a double
        // click sets `default`, the module's own. An effect's Mix goes to
        // the mix its power button switches it on with: the 0 % it is
        // stored with while off would silence it.
        let slider = |label: &'static str,
                      value: f64,
                      (min, max, default): (f64, f64, f64),
                      unit: &'static str,
                      with: fn(&TrackFx, f64) -> TrackFx|
         -> Element<'a, Message> {
            let fx = Rc::clone(fx);
            let set = Rc::clone(set);
            fx_slider(label, value, min, max, unit, move |v| {
                set.live(with(&fx, v))
            })
            .reset_to(default)
            .into()
        };
        // The power button's committed edit.
        let toggle = |on: bool, with: fn(&TrackFx, bool) -> TrackFx| set.committed(with(f, !on));
        match kind {
            FxKind::Eq => {
                let badge = Badge::Text(bands_badge(&f.eq));
                let mut body = Vec::new();
                if f.eq_on {
                    let fx_c = Rc::clone(fx);
                    let set_c = Rc::clone(set);
                    let input = self.analyzer_input();
                    body.push(
                        container(eq_graph(Rc::clone(fx), input, move |i, band| {
                            set_c.live(TrackFx {
                                eq_on: true,
                                ..fx_c.with_band(i, band)
                            })
                        }))
                        .padding(Padding {
                            top: EQ_GAP,
                            ..Padding::ZERO
                        })
                        .into(),
                    );
                }
                module(
                    "Equalizer",
                    f.eq_on,
                    badge,
                    toggle(f.eq_on, |fx, v| TrackFx {
                        eq_on: v,
                        ..fx.clone()
                    }),
                    Vec::new(),
                    body,
                )
            }
            FxKind::Comp => module(
                "Compressor",
                f.comp_on,
                Badge::Reduction(self.gain_reduction_db),
                toggle(f.comp_on, |fx, v| TrackFx {
                    comp_on: v,
                    ..fx.clone()
                }),
                vec![
                    slider(
                        "Threshold",
                        f.comp.threshold_db,
                        (-48.0, 0.0, CompSettings::DEFAULT.threshold_db),
                        "dB",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.comp.threshold_db = v;
                            n
                        },
                    ),
                    slider(
                        "Ratio",
                        f.comp.ratio,
                        (1.0, 12.0, CompSettings::DEFAULT.ratio),
                        ":1",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.comp.ratio = v;
                            n
                        },
                    ),
                    slider(
                        "Makeup",
                        f.comp.makeup_db,
                        (0.0, 18.0, CompSettings::DEFAULT.makeup_db),
                        "dB",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.comp.makeup_db = v;
                            n
                        },
                    ),
                ],
                Vec::new(),
            ),
            FxKind::DeEsser => simple_insert(
                "De-esser",
                f.de_esser_on,
                toggle(f.de_esser_on, |fx, v| TrackFx {
                    de_esser_on: v,
                    ..fx.clone()
                }),
                vec![
                    slider(
                        "Frequency",
                        f.de_esser.freq,
                        (2000.0, 16000.0, DeEsserSettings::DEFAULT.freq),
                        "Hz",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.de_esser.freq = v;
                            n
                        },
                    ),
                    slider(
                        "Threshold",
                        f.de_esser.threshold_db,
                        (-60.0, 0.0, DeEsserSettings::DEFAULT.threshold_db),
                        "dB",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.de_esser.threshold_db = v;
                            n
                        },
                    ),
                    slider(
                        "Range",
                        f.de_esser.range_db,
                        (0.0, 24.0, DeEsserSettings::DEFAULT.range_db),
                        "dB",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.de_esser.range_db = v;
                            n
                        },
                    ),
                ],
            ),
            FxKind::Gate => simple_insert(
                "Gate",
                f.gate_on,
                toggle(f.gate_on, |fx, v| TrackFx {
                    gate_on: v,
                    ..fx.clone()
                }),
                vec![
                    slider(
                        "Threshold",
                        f.gate.threshold_db,
                        (-80.0, 0.0, GateSettings::DEFAULT.threshold_db),
                        "dB",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.gate.threshold_db = v;
                            n
                        },
                    ),
                    slider(
                        "Range",
                        f.gate.range_db,
                        (0.0, 80.0, GateSettings::DEFAULT.range_db),
                        "dB",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.gate.range_db = v;
                            n
                        },
                    ),
                    slider(
                        "Attack",
                        f.gate.attack_ms,
                        (0.1, 50.0, GateSettings::DEFAULT.attack_ms),
                        "ms",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.gate.attack_ms = v;
                            n
                        },
                    ),
                    slider(
                        "Release",
                        f.gate.release_ms,
                        (10.0, 500.0, GateSettings::DEFAULT.release_ms),
                        "ms",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.gate.release_ms = v;
                            n
                        },
                    ),
                ],
            ),
            FxKind::Delay => simple_insert(
                "Delay",
                f.delay_on,
                toggle(f.delay_on, |fx, v| {
                    let mut n = TrackFx {
                        delay_on: v,
                        ..fx.clone()
                    };
                    n.delay.mix = audible_mix(v, n.delay.mix, AUDIBLE_DELAY_MIX);
                    n
                }),
                vec![
                    slider(
                        "Time",
                        f.delay.time_ms,
                        (1.0, 1500.0, DelaySettings::DEFAULT.time_ms),
                        "ms",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.delay.time_ms = v;
                            n
                        },
                    ),
                    slider(
                        "Feedback",
                        f.delay.feedback,
                        (0.0, 0.95, DelaySettings::DEFAULT.feedback),
                        "",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.delay.feedback = v;
                            n
                        },
                    ),
                    slider(
                        "Mix",
                        f.delay.mix,
                        (0.0, 1.0, AUDIBLE_DELAY_MIX),
                        "",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.delay.mix = v;
                            n
                        },
                    ),
                ],
            ),
            FxKind::Saturation => simple_insert(
                "Saturation",
                f.saturation_on,
                toggle(f.saturation_on, |fx, v| {
                    let mut n = TrackFx {
                        saturation_on: v,
                        ..fx.clone()
                    };
                    n.saturation.mix = audible_mix(v, n.saturation.mix, AUDIBLE_SATURATION_MIX);
                    n
                }),
                vec![
                    slider(
                        "Drive",
                        f.saturation.drive_db,
                        (0.0, 36.0, SaturationSettings::DEFAULT.drive_db),
                        "dB",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.saturation.drive_db = v;
                            n
                        },
                    ),
                    slider(
                        "Mix",
                        f.saturation.mix,
                        (0.0, 1.0, AUDIBLE_SATURATION_MIX),
                        "",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.saturation.mix = v;
                            n
                        },
                    ),
                ],
            ),
            FxKind::Doubler => simple_insert(
                "Doubler",
                f.doubler_on,
                toggle(f.doubler_on, |fx, v| {
                    let mut n = TrackFx {
                        doubler_on: v,
                        ..fx.clone()
                    };
                    n.doubler.mix = audible_mix(v, n.doubler.mix, AUDIBLE_DOUBLER_MIX);
                    n
                }),
                vec![
                    slider(
                        "Delay",
                        f.doubler.delay_ms,
                        (1.0, 50.0, DoublerSettings::DEFAULT.delay_ms),
                        "ms",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.doubler.delay_ms = v;
                            n
                        },
                    ),
                    slider(
                        "Depth",
                        f.doubler.depth_ms,
                        (0.0, 20.0, DoublerSettings::DEFAULT.depth_ms),
                        "ms",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.doubler.depth_ms = v;
                            n
                        },
                    ),
                    slider(
                        "Rate",
                        f.doubler.rate_hz,
                        (0.05, 8.0, DoublerSettings::DEFAULT.rate_hz),
                        "Hz",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.doubler.rate_hz = v;
                            n
                        },
                    ),
                    slider(
                        "Mix",
                        f.doubler.mix,
                        (0.0, 1.0, AUDIBLE_DOUBLER_MIX),
                        "",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.doubler.mix = v;
                            n
                        },
                    ),
                ],
            ),
            FxKind::Limiter => simple_insert(
                "Limiter",
                f.limiter_on,
                toggle(f.limiter_on, |fx, v| TrackFx {
                    limiter_on: v,
                    ..fx.clone()
                }),
                vec![
                    slider(
                        "Ceiling",
                        f.limiter.ceiling_db,
                        (-12.0, 0.0, LimiterSettings::DEFAULT.ceiling_db),
                        "dB",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.limiter.ceiling_db = v;
                            n
                        },
                    ),
                    slider(
                        "Release",
                        f.limiter.release_ms,
                        (1.0, 500.0, LimiterSettings::DEFAULT.release_ms),
                        "ms",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.limiter.release_ms = v;
                            n
                        },
                    ),
                ],
            ),
            // Reverb is a normal series insert: positionable, collapsible,
            // per-take.
            FxKind::Reverb => simple_insert(
                "Reverb",
                f.reverb_on,
                toggle(f.reverb_on, |fx, v| TrackFx {
                    reverb_on: v,
                    ..fx.clone()
                }),
                vec![
                    space_row(f, set, self.kept_spaces),
                    slider(
                        "Size",
                        f.reverb.room_size,
                        (0.0, 1.0, ReverbSettings::DEFAULT.room_size),
                        "",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.reverb.room_size = v;
                            n
                        },
                    ),
                    slider(
                        "Damping",
                        f.reverb.damping,
                        (0.0, 1.0, ReverbSettings::DEFAULT.damping),
                        "",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.reverb.damping = v;
                            n
                        },
                    ),
                    slider(
                        "Mix",
                        f.reverb.wet,
                        (0.0, 1.0, ReverbSettings::DEFAULT.wet),
                        "",
                        |fx, v| {
                            let mut n = fx.clone();
                            n.reverb.wet = v;
                            n
                        },
                    ),
                ],
            ),
        }
    }
}

/// The preset row: a preset replaces the whole insert chain (tone), but
/// keeps the user's custom plugin order. That includes `TrackFx`'s legacy
/// reverb send, reset to off: nothing else in the UI sets or clears it, so
/// an old take's audible send goes with a preset rather than staying for
/// good. Aux sends / output routing live on the track, so they're untouched.
/// Its pop-up reads the preset the chain is, else [`CUSTOM`], and its menu
/// checks that preset, as the Output and Interpretation menus check theirs;
/// a hairline closes the inspector's identity block under it.
///
/// A chain of the user's own is kept as it is replaced, and is an item of
/// the menu from then on (`kept`, before the presets): a preset took the
/// place of a chain tuned by hand for good, one click on a menu to look
/// through.
fn preset_row<'a>(fx: &TrackFx, set: &Setter, kept: &[TrackFx]) -> Element<'a, Message> {
    let preset = current_preset(fx);
    let own = kept.iter().position(|k| same_chain(k, fx));
    // A chain nothing else brings back goes with whatever is picked.
    let keep = (preset.is_none() && own.is_none()).then(|| Message::KeepChain {
        id: set.id.clone(),
        fx: fx.clone(),
    });
    let pick = |fx: TrackFx| keep.iter().cloned().chain(set.committed(fx)).collect();
    let mut items: Vec<MenuItem<Message>> = kept
        .iter()
        .enumerate()
        .map(|(i, k)| {
            MenuItem::new(custom_name(i), pick(k.clone()))
                .subtitle(Some(KEPT_CHAIN.to_string()))
                .selected(own == Some(i))
        })
        .collect();
    items.extend(FxPresets::vocal().into_iter().enumerate().map(|(i, p)| {
        let fx = TrackFx {
            order: fx.order.clone(),
            ..p.fx
        };
        let mut item = MenuItem::new(p.name, pick(fx))
            .subtitle(Some(p.description.to_string()))
            .selected(preset == Some(p.name));
        item.divider = i == 0 && !kept.is_empty();
        item
    }));
    let label = match preset {
        Some(name) => name.to_string(),
        None => custom_name(own.unwrap_or(kept.len())),
    };
    let row = row![
        studio_text("Preset")
            .size(type_scale::LABEL)
            .line_height(iced::Pixels(type_scale::LINE))
            .color(Studio::TEXT_SECONDARY),
        Space::new().width(Length::Fill),
        dropdown(
            &label,
            preset.is_none() && own.is_none(),
            Length::Fixed(PRESET_POPUP_WIDTH),
            PRESET_MENU_WIDTH,
            items,
        ),
    ]
    .align_y(Vertical::Center);
    column![
        container(row).width(Length::Fill).padding(Padding {
            top: 10.0,
            right: 14.0,
            bottom: 12.0,
            left: 14.0,
        }),
        container(Space::new())
            .width(Length::Fill)
            .height(1)
            .style(theme::fill(BLOCK_LINE)),
    ]
    .into()
}

/// Whether two chains sound the same but for their plugin order, which is
/// the user's whatever the chain ([`preset_row`]).
pub fn same_chain(a: &TrackFx, b: &TrackFx) -> bool {
    *a == TrackFx {
        order: a.order.clone(),
        ..b.clone()
    }
}

/// The preset pop-up's text for a chain no preset is, and the Space
/// pop-up's for a reverb no space is. (The preset's read "None", which is
/// no item of its menu, as soon as an effect was switched on.)
pub const CUSTOM: &str = "Custom";

/// The name of the `i`-th (0 first) of the settings of the user's own a
/// menu goes back to: "Custom", "Custom 2"….
fn custom_name(i: usize) -> String {
    match i {
        0 => CUSTOM.to_string(),
        i => format!("{CUSTOM} {}", i + 1),
    }
}

/// What the menu says of a chain it goes back to.
const KEPT_CHAIN: &str = "Your own settings, kept until you leave this song.";

/// The reverb's "Space" row: like [`preset_row`], with the reverbs of the
/// user's own a space replaced (`kept`) before the spaces.
fn space_row<'a>(fx: &TrackFx, set: &Setter, kept: &[ReverbSettings]) -> Element<'a, Message> {
    let space = current_space(&fx.reverb);
    let own = kept.iter().position(|k| *k == fx.reverb);
    let (label, placeholder) = space_label(&fx.reverb, kept);
    // The untouched defaults are nobody's work.
    let keep = (label != NO_SPACE && placeholder).then(|| Message::KeepSpace {
        id: set.id.clone(),
        reverb: fx.reverb,
    });
    let pick = |reverb: ReverbSettings| {
        let fx = TrackFx {
            reverb,
            ..fx.clone()
        };
        keep.iter().cloned().chain(set.committed(fx)).collect()
    };
    let mut items: Vec<MenuItem<Message>> = kept
        .iter()
        .enumerate()
        .map(|(i, k)| MenuItem::new(custom_name(i), pick(*k)).selected(own == Some(i)))
        .collect();
    items.extend(FxPresets::reverb().into_iter().enumerate().map(|(i, p)| {
        let mut item = MenuItem::new(p.name, pick(p.reverb)).selected(space == Some(p.name));
        item.divider = i == 0 && !kept.is_empty();
        item
    }));
    parameter_row(
        "Space",
        dropdown(
            &label,
            placeholder,
            Length::Fill,
            DROPDOWN_MENU_WIDTH,
            items,
        ),
        "",
    )
}

/// The Space pop-up's text before any space is chosen.
pub const NO_SPACE: &str = "Space…";

/// The reverb space `reverb` is, if any.
pub fn current_space(reverb: &ReverbSettings) -> Option<&'static str> {
    FxPresets::reverb()
        .into_iter()
        .find(|p| p.reverb == *reverb)
        .map(|p| p.name)
}

/// The Space pop-up's text and whether it is a placeholder: the space the
/// reverb is; [`NO_SPACE`] while it holds its untouched defaults (no space
/// chosen yet); else [`CUSTOM`], its values edited off every space, or the
/// one of the `kept` ones it is. (It read "Space…" whatever was chosen.)
pub fn space_label(reverb: &ReverbSettings, kept: &[ReverbSettings]) -> (String, bool) {
    if let Some(name) = current_space(reverb) {
        return (name.to_string(), false);
    }
    match kept.iter().position(|k| k == reverb) {
        Some(i) => (custom_name(i), false),
        None if *reverb == ReverbSettings::DEFAULT => (NO_SPACE.to_string(), true),
        None => (custom_name(kept.len()), true),
    }
}

/// The preset pop-up's width (the mockup's 118 px minimum).
const PRESET_POPUP_WIDTH: f32 = 118.0;
/// The preset menu's width.
const PRESET_MENU_WIDTH: f32 = 280.0;
/// `_Dropdown`'s default menu width.
const DROPDOWN_MENU_WIDTH: f32 = 184.0;

/// `_Dropdown`: a pop-up button reading `label` (a placeholder in
/// `TEXT_SECONDARY`), opening a studio menu of `items` just below it.
fn dropdown<'a>(
    label: &str,
    placeholder: bool,
    width: Length,
    menu_width: f32,
    items: Vec<MenuItem<Message>>,
) -> Element<'a, Message> {
    PopupMenu::new(
        popup_face(label.to_string(), placeholder, width),
        items,
        menu_width,
        Opens::BelowOnTap,
    )
    .into()
}

/// A module's badge.
enum Badge {
    None,
    Text(String),
    /// The compressor's live gain reduction (its meter's reading).
    Reduction(f64),
}

/// A generic insert's module: its header and (when on) a list of
/// parameter rows.
fn simple_insert<'a>(
    title: &'static str,
    on: bool,
    on_toggle: Vec<Message>,
    params: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    module(title, on, Badge::None, on_toggle, params, Vec::new())
}

/// An effect module (`DESIGN.md`): the header, then (when on) `above` (the
/// EQ's well) and the parameter rows 2 px apart; its padding, the panel's
/// opaque fill and a hairline under it. Off, the header alone at 55 % with
/// the "Bypassed" badge.
fn module<'a>(
    title: &'static str,
    on: bool,
    badge: Badge,
    on_toggle: Vec<Message>,
    params: Vec<Element<'a, Message>>,
    above: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let badge = if on {
        badge
    } else {
        Badge::Text(BYPASSED.into())
    };
    // In its layer on and off, so that the power button is the same one after
    // its press: a key's ring stays on it.
    let opacity = if on { 1.0 } else { BYPASSED_OPACITY };
    let keys = match (on, above.is_empty()) {
        (false, _) => EFFECTS_KEYS,
        (true, true) => EFFECT_KEYS,
        (true, false) => EQ_KEYS,
    };
    let header = opacity_layer(opacity, module_header(title, on, badge, keys, on_toggle));
    let mut content = Column::new().width(Length::Fill).push(header);
    if on {
        content = content.extend(above);
        if !params.is_empty() {
            content = content.push(Column::with_children(params).spacing(2).padding(Padding {
                top: PARAMS_GAP,
                ..Padding::ZERO
            }));
        }
    }
    // On the panel's fill of its own: the module dragged to a new place in
    // the chain is drawn over the others, and with none its rows showed
    // through it over theirs ("Threshold" over "Threshold").
    let module = container(
        column![
            container(content)
                .width(Length::Fill)
                .padding(MODULE_PADDING),
            container(Space::new())
                .width(Length::Fill)
                .height(1)
                .style(theme::fill(MODULE_LINE)),
        ]
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .style(theme::fill(Studio::PANEL));
    // One stop of Tab's: ↑ and ↓ go through it, and on to the next effect.
    column_of(EFFECTS, module)
}

/// The effects, as the keys go from one to the next
/// (`focus_traversal::column_of`).
const EFFECTS: &str = "effects";

/// What an effect's button says of the keys while it has the ring: Tab goes on
/// past the effect's sliders.
pub const EFFECT_KEYS: &str =
    "\u{2191} and \u{2193} go through its settings, \u{2190} and \u{2192} change one";

/// The same of the Equalizer: its bands have all the arrow keys themselves
/// ([`EQ_BAND_KEYS`]), so each is a stop of Tab's.
pub const EQ_KEYS: &str = "Tab goes to its bands, \u{2191} and \u{2193} to the other effects";

/// The same of one that is off, which has none.
pub const EFFECTS_KEYS: &str = "\u{2191} and \u{2193} go to the other effects";

/// How the keys come to set an effect's slider, its tooltip's last line.
pub const EFFECT_SLIDER_KEYS: &str =
    "Tab to the effect and \u{2193} to this to use \u{2190} and \u{2192}";

/// A module's header: the drag handle's dots, the power button, the name
/// (12 px medium) and the badge (11 px `TEXT_FAINT`, tabular). (The
/// handle's drag is the chain's: see `chain`.) `keys` is what the button says of
/// the keys while it has the ring.
fn module_header<'a>(
    title: &'static str,
    on: bool,
    badge: Badge,
    keys: &'static str,
    on_toggle: Vec<Message>,
) -> Element<'a, Message> {
    let badge_text = |text: String| {
        studio_text(text)
            .size(type_scale::LABEL)
            .line_height(iced::Pixels(type_scale::LINE))
            .tabular()
            .color(Studio::TEXT_FAINT)
    };
    let badge: Element<'a, Message> = match badge {
        Badge::None => Space::new().into(),
        Badge::Text(text) => badge_text(text).into(),
        Badge::Reduction(gr) => row![
            canvas_widget(GrBar { gr_db: gr }).width(18).height(6),
            badge_text(gr_badge(gr)),
        ]
        .spacing(6)
        .align_y(Vertical::Center)
        .into(),
    };
    row![
        canvas_widget(HandleDots).width(6).height(10),
        power_toggle(on, keys, on_toggle),
        studio_text(title)
            .size(type_scale::BODY)
            .font(font::MEDIUM)
            .line_height(iced::Pixels(type_scale::LINE))
            .color(Studio::TEXT_PRIMARY)
            .width(Length::Fill),
        badge,
    ]
    .spacing(8)
    .height(MODULE_HEADER)
    .align_y(Vertical::Center)
    .into()
}

/// The drag handle's dots: two columns of three, `#4A4A54`.
struct HandleDots;

impl canvas::Program<Message> for HandleDots {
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
            for col in 0..2 {
                for r in 0..3 {
                    frame.fill(
                        &Path::circle(
                            Point::new(1.5 + col as f32 * 3.0, 1.7 + r as f32 * 3.4),
                            1.0,
                        ),
                        HANDLE_DOT,
                    );
                }
            }
        })]
    }

    fn mouse_interaction(
        &self,
        _: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if cursor.is_over(bounds) {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::default()
        }
    }
}

/// How long the power button's fill takes to change (the toggle it
/// replaced kept this time, linear).
pub const TOGGLE_ANIMATION: Duration = Duration::from_millis(130);

/// An effect's power button (`DESIGN.md`, `controls::power_button`'s look:
/// an 18 px circle with the power glyph; on, `ACCENT` at 16 % behind
/// `ACCENT_BRIGHT`; off, `CONTROL` behind `TEXT_DISABLED`). A press
/// reports `on_tap` (the live edit and its commit), a double click's second
/// too: it switches in place, so it is no `controls::view_toggle`. The fill
/// changes over 130 ms, linear (`AnimatedContainer`); the glyph's colour at once.
fn power_toggle<'a>(on: bool, keys: &'static str, on_tap: Vec<Message>) -> Element<'a, Message> {
    let (_, glyph) = power_colors(on, false);
    let face = animated_container(
        line_icon(glyphs::POWER, 9.0, glyph).stroke(1.2),
        TOGGLE_ANIMATION,
    )
    .width(POWER_SIZE)
    .height(POWER_SIZE)
    .align((0.0, 0.0))
    .style(move |hovered| Decoration::fill(power_colors(on, hovered).0, POWER_SIZE / 2.0));
    let button = tap(face, on_tap, Some(mouse::Interaction::Pointer));
    material_tooltip(button, keys, 6.0).for_ring().into()
}

/// An FX parameter's readout, with a true minus sign, never rounded into a
/// value it is not. Levels read to a tenth of a dB, as the mixer's do: the
/// limiter's ceiling, -0.3 dB by default, read "0 dB", and the threshold the
/// same over two steps of its slider. Below 10 Hz or 10 ms it keeps a
/// decimal, and two below 1 Hz: the doubler's rate (0.05–8 Hz) read its
/// 0.6 Hz default as "1 Hz", then its 0.05 Hz end as "0.1 Hz"; the gate's
/// attack (from 0.1 ms) read "0 ms".
pub fn fx_value_label(v: f64, unit: &str) -> String {
    let fine = |x: f64| {
        if x < 10.0 {
            to_string_as_fixed(x, 1)
        } else {
            (x.round() as i64).to_string()
        }
    };
    let label = match unit {
        ":1" => format!("{} : 1", to_string_as_fixed(v, 1)),
        // Just under zero is zero, not "−0.0".
        "dB" => format!(
            "{} dB",
            to_string_as_fixed((v * 10.0).round() / 10.0 + 0.0, 1)
        ),
        "Hz" => {
            if v >= 1000.0 {
                format!("{} kHz", to_string_as_fixed(v / 1000.0, 1))
            } else if v < 1.0 {
                format!("{} Hz", to_string_as_fixed(v, 2))
            } else {
                format!("{} Hz", fine(v))
            }
        }
        "ms" => format!("{} ms", fine(v)),
        _ => format!("{}%", (v * 100.0).round() as i64),
    };
    minus_sign(label)
}

/// The value a text says of a parameter in `unit`, as [`fx_value_label`]
/// writes it and as one might ("800", "1.2 kHz", "0,5").
fn typed_fx(text: &str, unit: &str) -> Option<f64> {
    match unit {
        ":1" => number(text, &[("", 1.0), (":1", 1.0)]),
        "dB" => decibels(text).filter(|db| db.is_finite()),
        "Hz" => number(text, &[("", 1.0), ("hz", 1.0), ("khz", 1e3), ("k", 1e3)]),
        "ms" => number(text, &[("", 1.0), ("ms", 1.0), ("s", 1e3)]),
        _ => number(text, &[("", 0.01), ("%", 0.01)]),
    }
}

/// The least change of a parameter at `v` that its readout shows
/// ([`fx_value_label`]).
fn fx_shown(v: f64, unit: &str) -> f64 {
    match unit {
        ":1" | "dB" => 0.1,
        "Hz" if v >= 1000.0 => 100.0,
        "Hz" if v < 1.0 => 0.01,
        "Hz" | "ms" if v < 10.0 => 0.1,
        "Hz" | "ms" => 1.0,
        _ => 0.01,
    }
}

/// `_slider`: a parameter row (`controls::parameter_row`) — the 62 px
/// label, the thin slider, the value in its 54 px column. Build with
/// [`fx_slider`]; [`FxSliderRow::reset_to`] gives it a double click's value.
pub struct FxSliderRow<'a> {
    label: &'static str,
    unit: &'static str,
    slider: FxSlider<'a>,
}

/// An FX parameter's row at `value`, from `min` to `max`.
fn fx_slider<'a>(
    label: &'static str,
    value: f64,
    min: f64,
    max: f64,
    unit: &'static str,
    on_changed: impl Fn(f64) -> Message + 'a,
) -> FxSliderRow<'a> {
    FxSliderRow {
        label,
        unit,
        slider: FxSlider {
            value,
            min,
            max,
            reset: None,
            on_changed: Rc::new(on_changed),
            on_commit: Message::CommitFx,
        },
    }
}

impl FxSliderRow<'_> {
    /// A double click sets `value` (the module's default), as a press would.
    pub fn reset_to(mut self, value: f64) -> Self {
        let (min, max) = (self.slider.min, self.slider.max);
        self.slider.reset = Some(value.clamp(min.min(max), max.max(min)));
        self
    }
}

impl<'a> From<FxSliderRow<'a>> for Element<'a, Message> {
    fn from(row: FxSliderRow<'a>) -> Self {
        let label = fx_value_label(row.slider.value, row.unit);
        let resets = row.slider.reset.is_some();
        let FxSlider { min, max, .. } = row.slider;
        let unit = row.unit;
        let on_changed = row.slider.on_changed.clone();
        let steps = Steps::by_range(
            row.slider.value,
            (min, max),
            move |v| fx_shown(v, unit),
            move |v| on_changed(v),
        )
        .on_end(row.slider.on_commit.clone());
        let typed = Ask::default();
        let (on_changed, on_commit) = (row.slider.on_changed.clone(), row.slider.on_commit.clone());
        let value = typed_value(
            parameter_value(label.clone()),
            label,
            move |text| typed_fx(text, unit).map(|v| v.clamp(min.min(max), max.max(min))),
            move |v| vec![on_changed(v), on_commit.clone()],
            typed.clone(),
        );
        let slider = each(
            canvas_widget(row.slider)
                .width(Length::Fill)
                .height(SLIDER_HEIGHT),
        );
        let slider = stop(slider).steps(steps).types(typed);
        // A double click's reset, said as every resettable slider says it.
        let slider: Element<'a, Message> = if resets {
            material_tooltip(
                slider,
                with_reset_and_keys(row.label, EFFECT_SLIDER_KEYS),
                6.0,
            )
            .for_pointer()
            .into()
        } else {
            slider.into()
        };
        parameter_row_of(row.label, slider, value)
    }
}

/// The slider's hit row (`controls::SLIDER_HEIGHT`).
pub const SLIDER_HEIGHT: f32 = crate::ui::core::widgets::controls::SLIDER_HEIGHT;

/// The value a slider `width` wide from `min` to `max` sets at `dx` from
/// its left edge: inset by the knob's radius at each end, as the knob is
/// drawn (`controls::thin_slider_value`). Over the full width, a press on
/// the knob's centre read another value anywhere but mid-travel.
pub fn fx_slider_value(dx: f32, width: f32, min: f64, max: f64) -> f64 {
    min + f64::from(thin_slider_value(dx, width, KNOB)) * (max - min)
}

/// `_FxSlider`: the design's thin slider (`controls::draw_thin_slider`: a
/// 2 px track, the neutral fill, a 10 px knob), pressed as the other thin
/// sliders are (`controls::SliderGrip`): a press on the knob holds it where
/// it was grabbed and moves nothing; elsewhere it sets the value from the
/// pointer's x. Every move while held sets it from there; the release
/// commits once if the press changed it. A double click sets `reset` as it
/// ends, when it has one, and commits that.
struct FxSlider<'a> {
    value: f64,
    min: f64,
    max: f64,
    reset: Option<f64>,
    on_changed: Rc<dyn Fn(f64) -> Message + 'a>,
    on_commit: Message,
}

impl FxSlider<'_> {
    /// Where `v` sits along the track, 0 to 1.
    fn fraction(&self, v: f64) -> f32 {
        ((v - self.min) / (self.max - self.min)).clamp(0.0, 1.0) as f32
    }
}

/// A slider's hold ([`SliderGrip`]) and its drawing.
#[derive(Default)]
struct SliderState {
    grip: SliderGrip,
    cache: KeyedCache<(u64, u32, u32)>,
}

impl canvas::Program<Vec<Message>> for FxSlider<'_> {
    type State = SliderState;

    fn update(
        &self,
        state: &mut SliderState,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Vec<Message>>> {
        let width = bounds.width;
        let set = |x: f32| {
            let value = fx_slider_value(x, width, self.min, self.max);
            canvas::Action::publish(vec![(self.on_changed)(value)]).and_capture()
        };
        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let p = cursor.position_over(bounds)?;
                let knob_x = thin_slider_knob_x(self.fraction(self.value), width, KNOB);
                let pressed = state.grip.press(
                    p,
                    p.x - bounds.x,
                    knob_x,
                    knob_x,
                    KNOB / 2.0 + KNOB_GRAB_SLACK,
                );
                Some(pressed.map_or_else(canvas::Action::capture, set))
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) if state.grip.is_held() => {
                let p = pointer(cursor)?;
                let moved = state.grip.moved(p, p.x - bounds.x);
                Some(moved.map_or_else(canvas::Action::capture, set))
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let released = state.grip.release()?;
                let reset = self.reset.map(&*self.on_changed);
                let messages = released.messages(reset, self.on_commit.clone());
                Some(canvas::Action::publish(messages).and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &SliderState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let t = self.fraction(self.value);
        let size = bounds.size();
        vec![state.cache.draw(
            renderer,
            size,
            (
                u64::from(t.to_bits()),
                size.width.to_bits(),
                size.height.to_bits(),
            ),
            |frame| draw_thin_slider(frame, size, t, KNOB, SLIDER_FILL),
        )]
    }

    fn mouse_interaction(
        &self,
        state: &SliderState,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.grip.is_held() || cursor.is_over(bounds) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }
}

/// The interactive EQ, as wide as the module and [`EQ_HEIGHT`] tall. Each
/// band is a stop of the keyboard's (`focus_ring`), where its dot is: ← and →
/// move it by frequency, ↑ and ↓ by gain, and ⌥↑ and ⌥↓ narrow and widen it,
/// as the pointer's drag and the wheel do.
fn eq_graph<'a>(
    fx: Rc<TrackFx>,
    input: Option<EqInput<'a>>,
    on_changed: impl Fn(usize, EqBand) -> Message + 'a,
) -> Element<'a, Message> {
    let on_changed: Rc<dyn Fn(usize, EqBand) -> Message + 'a> = Rc::new(on_changed);
    let ringed: Rc<[Rc<Cell<bool>>]> = fx.eq.iter().map(|_| Rc::default()).collect();
    let graph = canvas_widget(OwnedEq {
        fx: fx.clone(),
        input,
        on_changed: on_changed.clone(),
        ringed: ringed.clone(),
    })
    .width(Length::Fill)
    .height(EQ_HEIGHT);
    let bands = responsive(move |size| {
        let band = |(i, band): (usize, &EqBand)| {
            let dot = eq::band_dot(
                band,
                f64::from(size.width),
                eq::plot_height(f64::from(EQ_HEIGHT)),
            );
            let (band, on_changed) = (*band, on_changed.clone());
            let steps = eq::band_steps(band, move |band| on_changed(i, band));
            let r = EQ_BAND_RING / 2.0;
            let target = stop(Space::new().width(EQ_BAND_RING).height(EQ_BAND_RING))
                .steps(steps.on_end(Message::CommitFx))
                .radius(r)
                .tells(ringed[i].clone());
            pin(target).x(dot.x as f32 - r).y(dot.y as f32 - r).into()
        };
        stack(fx.eq.iter().enumerate().map(band)).into()
    });
    let graph = stack![each(graph), bands].height(EQ_HEIGHT);
    material_tooltip(graph, with_keys_hint(EQ_TIP, EQ_KEYS_HINT), 6.0)
        .with_ring_within(EQ_BAND_KEYS)
        .into()
}

/// How far across the keyboard's ring goes round a band's dot.
const EQ_BAND_RING: f32 = 12.0;

/// The EQ graph's tooltip: what a drag does there and, as on every control
/// that has one, a double click.
pub const EQ_TIP: &str = "Drag a band to move it\nDouble-click it to reset its gain";

/// Its last line: the keys of a band that has the ring (`eq::band_steps`).
pub const EQ_KEYS_HINT: &str = "Tab to a band to use the arrow keys, with \u{2325} for its width";

/// And what each of them does, while a band has the ring.
pub const EQ_BAND_KEYS: &str = "\u{2190} and \u{2192} set its frequency, \u{2191} and \u{2193} \
     its gain,\n\u{2325}\u{2191} and \u{2325}\u{2193} its width";

/// The EQ graph over a chain the panel owns for this view.
struct OwnedEq<'a> {
    fx: Rc<TrackFx>,
    input: Option<EqInput<'a>>,
    on_changed: Rc<dyn Fn(usize, EqBand) -> Message + 'a>,
    /// Whether each band has the keyboard's ring, which shows its readout as
    /// a drag does.
    ringed: Rc<[Rc<Cell<bool>>]>,
}

impl OwnedEq<'_> {
    fn graph(&self) -> EqGraph<'_> {
        EqGraph {
            bands: &self.fx.eq,
            on: self.fx.eq_on,
            input: self.input,
            on_changed: Box::new(|i, band| (self.on_changed)(i, band)),
            on_commit: Message::CommitFx,
            ringed: self.ringed.iter().position(|band| band.get()),
        }
    }
}

impl canvas::Program<Vec<Message>> for OwnedEq<'_> {
    type State = eq::EqState;

    fn update(
        &self,
        state: &mut eq::EqState,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Vec<Message>>> {
        self.graph().update(state, event, bounds, cursor)
    }

    fn draw(
        &self,
        state: &eq::EqState,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        self.graph().draw(state, renderer, theme, bounds, cursor)
    }
}

// --------------------------------------------------------------- GR meter

/// The meter's full scale (dB of reduction).
pub const GR_MAX_DB: f64 = 18.0;

/// `_GrMeterState`'s reading and falling peak, stepped by a 50 ms poll for as
/// long as they have somewhere to go ([`GrMeter::at_rest`]). It polled ten
/// times more once still, and began again at any frame the window drew: a
/// page repainting once a second repainted another ten times with it, for as
/// long as the compressor was shown, with nothing playing. A new reading
/// needs no poll to be seen: it comes with a view built anew.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GrMeter {
    /// The last reading (dB).
    pub gr: f64,
    /// The falling peak (dB).
    pub peak: f64,
}

impl GrMeter {
    pub const POLL: Duration = Duration::from_millis(50);
    /// How far the peak falls per poll.
    pub const PEAK_FALL_DB: f64 = 0.8;

    /// Whether the meter shows reading `v`, its peak down on it: nothing
    /// more moves until the reading does.
    pub fn at_rest(&self, v: f64) -> bool {
        self.gr == v && self.peak == v
    }

    /// `_poll` with reading `v`.
    pub fn poll(&mut self, v: f64) {
        self.gr = v;
        self.peak = v.max(self.peak - Self::PEAK_FALL_DB);
    }
}

/// `_GrMeter`'s readout: "0.0" under 0.05 dB, else "-6.0"; "—" with no
/// reading (the engine's meter read NaN): it read "-NaN".
pub fn gr_readout(gr: f64) -> String {
    if !gr.is_finite() {
        "\u{2014}".to_string()
    } else if gr < 0.05 {
        "0.0".to_string()
    } else {
        format!("-{}", to_string_as_fixed(gr, 1))
    }
}

/// `_GrMeter`'s bar, following the reading the host passed in: a short 2 px
/// bar before the compressor's badge, the reduction filling it (the accent
/// deepening to red as it deepens) under a falling peak tick.
struct GrBar {
    gr_db: f64,
}

#[derive(Default)]
struct GrState {
    meter: GrMeter,
    /// When the next poll is due, while the meter is not at rest.
    next: Option<Instant>,
    cache: KeyedCache<(u64, u64, u32, u32)>,
}

impl canvas::Program<Message> for GrBar {
    type State = GrState;

    fn update(
        &self,
        state: &mut GrState,
        event: &canvas::Event,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let canvas::Event::Window(window::Event::RedrawRequested(now)) = event else {
            return None;
        };
        let now = *now;
        // No reading (NaN, a dash in the badge) shows as no reduction.
        let reading = if self.gr_db.is_nan() { 0.0 } else { self.gr_db };
        if state.meter.at_rest(reading) {
            state.next = None;
            return None;
        }
        // Come to move: the first poll is due a poll's time on.
        let due = *state.next.get_or_insert(now + GrMeter::POLL);
        if now < due {
            return Some(canvas::Action::request_redraw_at(due));
        }
        state.meter.poll(reading);
        state.next = (!state.meter.at_rest(reading)).then(|| now + GrMeter::POLL);
        state.next.map(canvas::Action::request_redraw_at)
    }

    fn draw(
        &self,
        state: &GrState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        let t = state.meter.gr / GR_MAX_DB;
        let peak = state.meter.peak / GR_MAX_DB;
        vec![state.cache.draw(
            renderer,
            size,
            (
                t.to_bits(),
                peak.to_bits(),
                size.width.to_bits(),
                size.height.to_bits(),
            ),
            |frame| draw_gr(frame, size, t, peak),
        )]
    }
}

/// Flutter's `Color.lerp`.
fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

/// The bar's fill color at `t` of full scale: the accent deepening to
/// `Studio.record`.
pub fn gr_color(t: f64) -> Color {
    lerp_color(
        Studio::ACCENT,
        Studio::RECORD,
        (t.clamp(0.0, 1.0) * 1.6).clamp(0.0, 1.0) as f32,
    )
}

/// `_GrPainter`: a 2 px track (`CONTROL_ACTIVE`), the reduction's fill and
/// a 1 px peak tick the box's height.
fn draw_gr(frame: &mut Frame, size: Size, t: f64, peak: f64) {
    let cy = (size.height / 2.0).round();
    let r = Radius::from(1.0);
    frame.fill(
        &Path::rounded_rectangle(Point::new(0.0, cy - 1.0), Size::new(size.width, 2.0), r),
        Studio::CONTROL_ACTIVE,
    );
    let tc = t.clamp(0.0, 1.0);
    if tc > 0.0 {
        frame.fill(
            &Path::rounded_rectangle(
                Point::new(0.0, cy - 1.0),
                Size::new(size.width * tc as f32, 2.0),
                r,
            ),
            gr_color(tc),
        );
    }
    let pc = peak.clamp(0.0, 1.0);
    if pc > 0.01 {
        let x = (size.width * pc as f32).min(size.width - 1.0).max(1.0);
        frame.fill_rectangle(
            Point::new(x - 0.5, 0.0),
            Size::new(1.0, size.height),
            Studio::TEXT_SECONDARY,
        );
    }
}
