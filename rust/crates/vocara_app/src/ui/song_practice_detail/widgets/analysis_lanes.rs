//! Port of `ui/song_practice_detail/widgets/analysis_lanes.dart`: the
//! fold-out analysis area under a vocal take — a toolbar toggling which
//! sub-lanes show, then those lanes (pitch, loudness, spectrogram, power,
//! notes, techniques), all sharing the timeline and the header-column width
//! with the parent track.
//!
//! Every lane takes plain data (the take, the viewport, the playhead, the
//! analysis) and reports [`Message`]s named after what the Dart widget
//! called: the analysis cache's `toggleLane` / `healLane`, and the screen's
//! `onAddNote` / `onEditNote` / `onAddTechnique` / `onEditTechnique`
//! callbacks. The screen builds [`analysis_lanes`] from its detail view
//! model (Dart read `vm` directly) and routes the messages back.
//!
//! How the Dart structure maps:
//!
//! - The heal on build: Dart posted `vm.analysis.healLane(id)` after every
//!   build that found the lane lacking data the cache let go. An iced view
//!   cannot act while it is built, so the screen hands the lanes what
//!   `!vm.liveMonitor && laneLacksData(id)` said, with the revision it built
//!   from ([`AnalysisLanes::lacks_data`]); after the frame that shows them
//!   (the redraw, Dart's post-frame callback) the lanes report
//!   [`Message::HealLane`] once per revision — a rebuild with nothing new
//!   asks nothing, as Dart's did not rebuild then.
//! - The spectrogram lane's take image: Dart's `SpectrogramImage` widget
//!   rendered it in its own state; here the screen keeps a [`LaneImage`] per
//!   take whose spectrogram lane is on screen, [`LaneImage::sync`]s it after
//!   each update and lands its renders ([`Message::ImageRendered`]).
//! - `ValueListenable<Duration> position`: an iced view is rebuilt on every
//!   message, so each lane takes the playhead (`position_ms`) as it is when
//!   built. The still layers (the loudness envelope) keep a cache keyed by
//!   what they show — the metrics by `Arc` identity, the spans by value —
//!   never by the playhead, which is its own canvas on top: a tick redraws
//!   the playheads and the power spectrum (which follows it), nothing else.
//! - `Positioned` children of a clipping `Stack`: iced's `pin` squeezes a
//!   child into the room left of its position, so a take box or a marker
//!   reaching past the lane's edge would be squashed (and its time axis with
//!   it). The lanes place them with [`Placed`], which lays the child out at
//!   its own size wherever it lands, as Flutter did, and clip to the lane;
//!   a marker lane's chips with [`MarkerChips`], which also keeps each
//!   label clear of the next marker and a pill inside the lane's end.
//! - The marker lanes' range drag lives in the lane's canvas state, in
//!   TIMES, as Dart held it in its `State`.
//!
//! The look is `rust/DESIGN.md`'s take lanes: a 28 px bar of sentence-case
//! lane tabs (each a toggle, lit while its lane shows), then the lanes on
//! `WELL` wells; the header column beside them holds each lane's header cell
//! (its name in 11 px and its readout, the pitch lane's score at 18 px
//! semibold), the first cell reaching up beside the tab bar. Every lane is
//! built as a [`LanePart`]: on its own (the `*_lane` functions) it is a
//! header cell and a body side by side.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, Weak};

use crate::ui::core::text;
use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{overlay, renderer, Clipboard, Shell, Widget};
use iced::alignment::Vertical;
use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke};
use iced::widget::text::Wrapping;
use iced::widget::{
    canvas as canvas_widget, column, container, mouse_area, responsive, row, stack, Space,
};
use iced::{
    mouse, window, Border, Color, Element, Event, Length, Padding, Point, Rectangle, Renderer,
    Shadow, Size, Task, Theme, Vector,
};
use vocara_model::models::audio_track::AudioTrack;
use vocara_model::models::spectrogram::{AnalysisFraming, Spectrogram};
use vocara_model::models::voice_metrics::VoiceMetrics;
use vocara_model::util::dart_num::{clamp_f64, round_to_i64};
use vocara_services::spectrogram_service::NoAnalysis;

use super::pitch_lane::{lane_visible_frames, pitch_lane, LANE_MARGIN_PX, PITCH_LANE_HEIGHT};
use super::track_row::TRACK_HEADER_W;
use super::voiceprint_view::no_analysis_hint;
use crate::ui::core::icons::{self, Icon};
use crate::ui::core::theme::{alpha, boxed, faded, fill, font, type_scale, Studio};
use crate::ui::core::widgets::button::{self, button};
use crate::ui::core::widgets::controls::{tab, tab_strip, view_toggle, TabSize};
use crate::ui::core::widgets::fading_scrollbar::{self, scrollable};
use crate::ui::core::widgets::focus_ring::control;
use crate::ui::core::widgets::gesture::{pointer, DRAG_SLOP};
use crate::ui::core::widgets::line_icon::{glyphs, line_icon, Glyph};
use crate::ui::core::widgets::material_tooltip::material_tooltip;
use crate::ui::core::widgets::painter::{curve_step, Drawn, KeyedCache, Same};
use crate::ui::core::widgets::spectrogram_painter::{
    FrequencyGridPainter, PowerSpectrumPainter, RenderRequest, Rendered, SpectrogramImage,
};
use crate::ui::core::widgets::studio_text::{self, studio_text};
use crate::ui::core::widgets::waveform_painter::{crisp, line_runs, playhead_x, PlayheadPainter};
use crate::ui::core::widgets::wrap::Wrap;
pub use crate::ui::song_practice_detail::view_model::analysis_cache::AnalysisLane;
use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::{
    TechniqueNames, DELETED_TECHNIQUE,
};

#[cfg(test)]
mod tests;

/// Height of a notes / techniques marker lane.
pub const MARKER_LANE_HEIGHT: f32 = 40.0;

/// Height of the lane tab bar, its 1 px bottom line included.
pub const LANE_TOOLBAR_HEIGHT: f32 = 28.0;

/// How far a marker chip sits in from its lane's top and bottom.
const CHIP_INSET: f32 = 9.0;

/// The loudness lane's fixed window under the take's peak (dB).
pub const LOUDNESS_RANGE_DB: f64 = 48.0;

/// The dBFS scale the dock's Dynamics tab reads loudness on, bottom to top:
/// its plot ([`LoudnessLook::ACCENT`]) and the span bar under it alike.
pub const DYNAMICS_DBFS: (f64, f64) = (-60.0, 0.0);

/// `kTouchSlop`: how far a tap may travel before it is no tap.
const TAP_SLOP: f32 = 18.0;

/// `_laneLabels`: the lane tab's label for each lane.
pub fn lane_label(lane: AnalysisLane) -> &'static str {
    match lane {
        AnalysisLane::Pitch => "Pitch",
        AnalysisLane::Loudness => "Loudness",
        AnalysisLane::Spectrogram => "Spectrogram",
        AnalysisLane::Power => "Power",
        AnalysisLane::Notes => "Notes",
        AnalysisLane::Technique => "Techniques",
    }
}

/// What the lanes ask of the screen, each named after the call the Dart
/// widget made.
#[derive(Debug, Clone)]
pub enum Message {
    /// A toolbar chip: `vm.analysis.toggleLane(trackId, lane)`.
    ToggleLane {
        track_id: String,
        lane: AnalysisLane,
    },
    /// The lanes are on screen lacking data the cache let go:
    /// `vm.analysis.healLane(trackId)` (see [`AnalysisLanes::lacks_data`]).
    HealLane(String),
    /// A tap (`end_ms: None`, a point) or a drag (the range, in time order)
    /// on the notes lane: `onAddNote(startMs, endMs)`.
    AddNote { start_ms: i64, end_ms: Option<i64> },
    /// A note's chip (its id) was tapped: `onEditNote(note)`.
    EditNote(String),
    /// A right-click on a note's chip (its id): its menu.
    NoteMenu(String),
    /// A tap or a drag on the technique lane: `onAddTechnique(startMs,
    /// endMs)`.
    AddTechnique { start_ms: i64, end_ms: Option<i64> },
    /// A technique marker's chip (its id) was tapped:
    /// `onEditTechnique(marker)`.
    EditTechnique(String),
    /// A cluster of notes too close to draw apart (their ids, in time
    /// order) was tapped: the screen lists them to open one.
    NoteCluster(Vec<String>),
    /// The same for technique markers.
    TechniqueCluster(Vec<String>),
    /// The spectrogram lane's take image finished rendering; hand it to the
    /// take's [`LaneImage::rendered`].
    ImageRendered(Rendered),
}

// ------------------------------------------------------------- geometry

/// Absolute timeline ms → x in a lane `width` wide showing `dur` ms from
/// `view_start` (`xOf`; 0 with no timeline).
pub fn lane_x_of(ms: i64, dur: i64, view_start: i64, width: f64) -> f64 {
    if dur <= 0 {
        0.0
    } else {
        (ms - view_start) as f64 / dur as f64 * width
    }
}

/// x in a lane → absolute timeline ms (`msOf`; 0 with no timeline).
pub fn lane_ms_of(x: f64, dur: i64, view_start: i64, width: f64) -> i64 {
    if dur <= 0 {
        0
    } else {
        round_to_i64(view_start as f64 + x / width * dur as f64)
    }
}

/// `xOf(take start)` and the take box's width (at least a pixel): where the
/// spectrogram lane places the take, whose image maps the take's own time
/// over that box.
pub fn take_box(
    track_start_ms: i64,
    track_duration_ms: i64,
    dur: i64,
    view_start: i64,
    width: f64,
) -> (f64, f64) {
    let start_x = lane_x_of(track_start_ms, dur, view_start, width);
    let end_x = lane_x_of(
        track_start_ms.wrapping_add(track_duration_ms),
        dur,
        view_start,
        width,
    );
    let w = end_x - start_x;
    (start_x, if w < 1.0 { 1.0 } else { w })
}

/// The held drag's range in time order (`_dragRange`). A right-to-left
/// drag must reach `onAdd` (and the editors, whose header tells a range from
/// a point by end > start) as the same range a left-to-right one would.
pub fn ordered_range(start_ms: i64, cur_ms: i64) -> (i64, i64) {
    if start_ms < cur_ms {
        (start_ms, cur_ms)
    } else {
        (cur_ms, start_ms)
    }
}

/// The live range-selection highlight's left and width for a held range,
/// drawn from the times so a page flip carries it with the content (clamped
/// to the box once part of it scrolls out).
pub fn drag_highlight(range: (i64, i64), dur: i64, view_start: i64, width: f64) -> (f64, f64) {
    let left = clamp_f64(lane_x_of(range.0, dur, view_start, width), 0.0, width);
    let right = clamp_f64(lane_x_of(range.1, dur, view_start, width), 0.0, width);
    // Dart's clamp(1.0, w) throws on a lane narrower than a pixel; it never
    // gets a drag there.
    let w = if width < 1.0 {
        width.max(0.0)
    } else {
        clamp_f64(right - left, 1.0, width)
    };
    (left, w)
}

/// Where a marker sits on its lane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MarkerBox {
    /// A range bar from `left` (clamped into the viewport, so the icon and
    /// label anchored at its left stay visible when the range begins
    /// off-screen), at least 22 px wide.
    Range { left: f64, width: f64 },
    /// A content-sized point pill from `left`.
    Point { left: f64 },
}

/// `_marker`: the box of a marker from `start_ms` (to `end_ms` for a
/// range) on a lane `width` wide, or `None` when it lies wholly outside the
/// view: ended 20 px before it (a pill has a width of its own), or begins
/// where it ends (placed there, it showed nothing, and yet the keyboard's
/// ring went to it, and Space opened it).
pub fn marker_box(
    start_ms: i64,
    end_ms: Option<i64>,
    dur: i64,
    view_start: i64,
    width: f64,
) -> Option<MarkerBox> {
    match end_ms {
        Some(end) if end > start_ms => {
            let xs = lane_x_of(start_ms, dur, view_start, width);
            let xe = lane_x_of(end, dur, view_start, width);
            if xe < -20.0 || xs >= width {
                return None;
            }
            let left = clamp_f64(xs, 0.0, width.max(0.0));
            Some(MarkerBox::Range {
                left,
                width: (xe - left).max(22.0),
            })
        }
        _ => {
            let x = lane_x_of(start_ms, dur, view_start, width);
            if x < -20.0 || x > width {
                return None;
            }
            Some(MarkerBox::Point { left: x })
        }
    }
}

// ------------------------------------------------------- the take image

/// The spectrogram lane's take image, which the screen keeps per take while
/// its spectrogram lane is on screen (Dart's `SpectrogramImage` held it in
/// its own state).
#[derive(Default)]
pub struct LaneImage {
    image: SpectrogramImage,
    /// The spectrogram the image is (or is being rendered) for.
    shown: Option<Arc<Spectrogram>>,
}

impl LaneImage {
    pub fn new() -> Self {
        Self::default()
    }

    /// Brings the image up to `spectrogram`, the one the lane shows (`None`
    /// while it loads, without one, or once the lane is folded in: the image
    /// goes, as Dart's went with its widget). Call it after every update
    /// while the take's lanes are on screen, and run the render it returns;
    /// [`Message::ImageRendered`] brings it back.
    pub fn sync(&mut self, spectrogram: Option<&Arc<Spectrogram>>) -> Task<Message> {
        match self.sync_request(spectrogram) {
            Some(request) => request.into_task(Message::ImageRendered),
            None => Task::none(),
        }
    }

    /// [`Self::sync`], handing back the render to run instead of a task.
    pub fn sync_request(
        &mut self,
        spectrogram: Option<&Arc<Spectrogram>>,
    ) -> Option<RenderRequest> {
        let Some(spec) = spectrogram else {
            *self = Self::default();
            return None;
        };
        self.shown = Some(Arc::clone(spec));
        self.image.show(spec)
    }

    /// Brings up the part of the take the lane shows, `from_ms` to `to_ms`
    /// from the take's start, in full where the image of the whole has too
    /// few columns ([`SpectrogramImage::show_part`]). Call it when
    /// [`Self::sync_request`] has nothing to run, and run what it returns the
    /// same way.
    pub fn part_request(&mut self, from_ms: i64, to_ms: i64) -> Option<RenderRequest> {
        self.image
            .show_part(from_ms as f64 / 1000.0, to_ms as f64 / 1000.0)
    }

    /// Lands a render ([`Message::ImageRendered`]); a stale one is dropped.
    pub fn rendered(&mut self, done: Rendered) {
        self.image.rendered(done);
    }

    /// [`SpectrogramImage::part`].
    #[cfg(test)]
    pub fn part(&self) -> Option<std::ops::Range<usize>> {
        self.image.part()
    }

    /// Whether the image (rendered or rendering) is `spec`'s.
    pub fn shows(&self, spec: &Arc<Spectrogram>) -> bool {
        self.shown.as_ref().is_some_and(|s| Arc::ptr_eq(s, spec))
    }
}

// ------------------------------------------------------------ the lanes

/// `AnalysisLanes(...)`: the toolbar and the lanes shown for a take. Build
/// it with [`analysis_lanes`], configure it and convert it into an
/// [`Element`].
pub struct AnalysisLanes<'a> {
    track: &'a AudioTrack,
    color: Color,
    lanes: BTreeSet<AnalysisLane>,
    timeline_duration_ms: i64,
    view_start_ms: i64,
    position_ms: i64,
    metrics_loading: bool,
    metrics: Option<Arc<VoiceMetrics>>,
    spectrogram_loading: bool,
    spectrogram: Option<Arc<Spectrogram>>,
    image: Option<&'a LaneImage>,
    no_analysis: Option<NoAnalysis>,
    lacks_data: Option<u64>,
    technique_names: Option<&'a TechniqueNames>,
}

/// The lanes of `track` (`vm.analysis.lanesFor(id)`: `lanes`) on a lane
/// showing `timeline_duration_ms` of the timeline, with the playhead at
/// `position_ms` (absolute). From 0, no analysis, nothing lacking until
/// configured.
pub fn analysis_lanes(
    track: &AudioTrack,
    lanes: BTreeSet<AnalysisLane>,
    timeline_duration_ms: i64,
    position_ms: i64,
) -> AnalysisLanes<'_> {
    AnalysisLanes {
        track,
        color: Studio::track_color(0),
        lanes,
        timeline_duration_ms,
        view_start_ms: 0,
        position_ms,
        metrics_loading: false,
        metrics: None,
        spectrogram_loading: false,
        spectrogram: None,
        image: None,
        no_analysis: None,
        lacks_data: None,
        technique_names: None,
    }
}

impl<'a> AnalysisLanes<'a> {
    /// The library's names, which the technique markers read (without, the
    /// names they were made with).
    pub fn technique_names(mut self, names: &'a TechniqueNames) -> Self {
        self.technique_names = Some(names);
        self
    }

    /// The take's colour (`track_row::take_color`), which its loudness
    /// envelope and technique chips are drawn in.
    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    /// `vm.playback.viewStartMs`.
    pub fn view_start_ms(mut self, ms: i64) -> Self {
        self.view_start_ms = ms;
        self
    }

    /// `metricsLoadingFor(id)` and `metricsFor(id)` (the pitch, loudness and
    /// power lanes).
    pub fn metrics(mut self, loading: bool, metrics: Option<Arc<VoiceMetrics>>) -> Self {
        self.metrics_loading = loading;
        self.metrics = metrics;
        self
    }

    /// `spectrogramLoadingFor(id)` and `spectrogramFor(id)` (the spectrogram
    /// and power lanes), with the take's image (see [`LaneImage`]).
    pub fn spectrogram(
        mut self,
        loading: bool,
        spectrogram: Option<Arc<Spectrogram>>,
        image: &'a LaneImage,
    ) -> Self {
        self.spectrogram_loading = loading;
        self.spectrogram = spectrogram;
        self.image = Some(image);
        self
    }

    /// Why the take has no analysis (`AnalysisCache::no_analysis_for`), which
    /// the lanes left without say.
    pub fn no_analysis(mut self, why: Option<NoAnalysis>) -> Self {
        self.no_analysis = why;
        self
    }

    /// `!vm.liveMonitor && vm.analysis.laneLacksData(id)`, and the revision
    /// of the screen the lanes are built from (bumped on every change it
    /// notifies): while it holds, the lanes report [`Message::HealLane`]
    /// after the frame that shows them, once per revision.
    pub fn lacks_data(mut self, lacks: bool, revision: u64) -> Self {
        self.lacks_data = lacks.then_some(revision);
        self
    }
}

impl<'a> From<AnalysisLanes<'a>> for Element<'a, Message> {
    fn from(l: AnalysisLanes<'a>) -> Self {
        let track = l.track;
        let id = track.id.clone();
        let dur = l.timeline_duration_ms;
        let view_start = l.view_start_ms;
        let position = l.position_ms;
        let silent = l.metrics.as_ref().is_some_and(is_silent);
        let mut parts: Vec<LanePart<'a>> = Vec::new();
        if l.lanes.contains(&AnalysisLane::Pitch) {
            let (header, body) = pitch_lane(
                track,
                dur,
                position,
                TRACK_HEADER_W,
                l.metrics_loading,
                l.metrics.clone(),
            )
            .view_start_ms(view_start)
            .no_analysis(l.no_analysis)
            .parts();
            parts.push(LanePart {
                header,
                body,
                height: PITCH_LANE_HEIGHT,
            });
        }
        if l.lanes.contains(&AnalysisLane::Loudness) {
            parts.push(loudness_part(
                track,
                l.color,
                dur,
                view_start,
                position,
                l.metrics_loading,
                l.metrics.clone(),
                l.no_analysis,
            ));
        }
        if l.lanes.contains(&AnalysisLane::Spectrogram) {
            parts.push(spectrogram_part(
                track,
                dur,
                view_start,
                position,
                l.spectrogram_loading,
                l.spectrogram.clone(),
                silent,
                l.image,
                l.no_analysis,
            ));
        }
        if l.lanes.contains(&AnalysisLane::Power) {
            parts.push(power_part(
                track,
                position,
                l.spectrogram_loading,
                l.spectrogram.as_deref(),
                l.metrics.as_deref(),
                silent,
                l.no_analysis,
            ));
        }
        if l.lanes.contains(&AnalysisLane::Notes) {
            parts.push(notes_part(track, dur, view_start, position));
        }
        if l.lanes.contains(&AnalysisLane::Technique) {
            parts.push(technique_part(
                track,
                l.technique_names,
                l.color,
                dur,
                view_start,
                position,
            ));
        }
        // The header column: the first lane's cell reaches up beside the
        // tab bar; the bodies sit under it.
        let mut headers = column![].width(TRACK_HEADER_W);
        let mut bodies = column![lane_toolbar(&l.lanes, &id)].width(Length::Fill);
        if parts.is_empty() {
            headers = headers.push(header_cell(Space::new().into(), LANE_TOOLBAR_HEIGHT));
        }
        for (i, part) in parts.into_iter().enumerate() {
            let reach = if i == 0 { LANE_TOOLBAR_HEIGHT } else { 0.0 };
            headers = headers.push(header_cell(part.header, part.height + reach));
            bodies = bodies.push(body_cell(part.body, part.height));
        }
        heal_after_frame(row![headers, bodies].into(), id, l.lacks_data)
    }
}

/// Reports [`Message::HealLane`] after a frame shows the lanes lacking data,
/// once per revision (Dart's `addPostFrameCallback` on each build).
fn heal_after_frame<'a>(
    content: Element<'a, Message>,
    track_id: String,
    lacks: Option<u64>,
) -> Element<'a, Message> {
    Wrap::<Message, Option<u64>>::new(
        content,
        Box::new(move |asked, event, _, _, shell| {
            let Some(revision) = lacks else {
                return;
            };
            if matches!(event, Event::Window(window::Event::RedrawRequested(_)))
                && *asked != Some(revision)
            {
                *asked = Some(revision);
                shell.publish(Message::HealLane(track_id.clone()));
            }
        }),
    )
    .into()
}

// ---------------------------------------------------------- the toolbar

/// `_LaneToolbar`: a lane tab per [`AnalysisLane`] (`DESIGN.md`, Tabs, at
/// the lane size), lit while that lane shows; a tap toggles it
/// ([`Message::ToggleLane`]). The lanes are toggles, not one choice, so each
/// tab is a strip of its own. A 1 px `BORDER_SUBTLE` line under them.
pub fn lane_toolbar<'a>(active: &BTreeSet<AnalysisLane>, track_id: &str) -> Element<'a, Message> {
    let mut tabs = row![].spacing(2).align_y(Vertical::Center);
    for l in AnalysisLane::ALL {
        let track_id = track_id.to_string();
        let on = active.contains(&l);
        // A double click leaves the lane as its first click did
        // (`view_toggle`).
        tabs = tabs.push(view_toggle(
            on,
            tab_strip(
                vec![tab(l, lane_label(l))],
                on.then_some(l),
                TabSize::Lane,
                move |lane| Message::ToggleLane {
                    track_id: track_id.clone(),
                    lane,
                },
            ),
        ));
    }
    // Scroll rather than overflow where the lane is narrower than its tabs
    // (1100 px and below, with the side panels open), as the dock's strip
    // does, the tabs faded out at an edge with more beyond it, under an
    // arrow that pages the strip that way (`edge_faded`).
    let strip = scrollable(
        container(tabs)
            .padding([0, 8])
            .height(Length::Fill)
            .align_y(Vertical::Center),
    )
    .horizontal()
    .width(Length::Fill)
    .height(Length::Fill);
    let strip = container(edge_faded(strip.into(), Studio::BACKGROUND)).padding(Padding {
        right: SCROLLBAR_ROOM,
        ..Padding::ZERO
    });
    column![strip, rule(true)]
        .width(Length::Fill)
        .height(LANE_TOOLBAR_HEIGHT)
        .into()
}

/// The room a lane's tab strip leaves at its right end for the timeline's
/// scrollbar, which lies over the lanes' right edge: its track, the thumb
/// and the margins beside it (`fading_scrollbar`). Once the bar shows, a
/// press on its track is the bar's, so a press on the strip's right arrow
/// there paged the timeline instead of the tabs (the arrow's outer half, at
/// any window width).
pub const SCROLLBAR_ROOM: f32 =
    fading_scrollbar::THICKNESS + 2.0 * fading_scrollbar::CROSS_AXIS_MARGIN;

/// How far a sideways strip's tabs fade out over, inside the arrow at an
/// edge.
pub const EDGE_FADE: f32 = 24.0;

/// How wide the arrow at a faded edge is, from the edge in: a press there
/// pages the strip that way.
pub const EDGE_ARROW_WIDTH: f32 = 20.0;

/// The arrow's glyph size.
const EDGE_ARROW_SIZE: f32 = 14.0;

/// Which edges of a sideways scroll view showing `translation` into
/// `content` (in `bounds`) have more beyond them: `(left, right)`.
pub fn more_beyond(bounds: Rectangle, content: Rectangle, translation: Vector) -> (bool, bool) {
    let hidden = content.width - bounds.width;
    (translation.x > 0.5, hidden - translation.x > 0.5)
}

/// `strip` (a sideways scroll view on `background`), its content faded out
/// over [`EDGE_FADE`] at an edge with more beyond it, inside a chevron
/// pointing that way ([`EDGE_ARROW_WIDTH`]) which pages the strip on a
/// press (the strip less what the arrows and fades cover: the tab cut at
/// the edge comes in whole). Cut at the lane's edge
/// with no sign that it scrolled, the last tab read "Tec"; faded, it still
/// read as a tab cut short, and a mouse with no sideways wheel had no way
/// to it.
fn edge_faded<'a>(strip: Element<'a, Message>, background: Color) -> Element<'a, Message> {
    Element::new(EdgeFaded { strip, background })
}

/// [`edge_faded`]'s widget.
struct EdgeFaded<'a> {
    strip: Element<'a, Message>,
    background: Color,
}

/// Which edges of the strip had more beyond them at its last event,
/// `(left, right)`, and the arrow the pointer was over (as
/// [`edge_arrow_at`]).
#[derive(Default)]
struct Seen((bool, bool), Option<f32>);

impl EdgeFaded<'_> {
    /// Reads the scroll view's bounds, content and scroll.
    fn read(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
    ) -> Option<(Rectangle, Rectangle, Vector)> {
        #[derive(Default)]
        struct Read(Option<(Rectangle, Rectangle, Vector)>);
        impl Operation for Read {
            fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
                operate(self);
            }
            fn scrollable(
                &mut self,
                _id: Option<&iced::advanced::widget::Id>,
                bounds: Rectangle,
                content_bounds: Rectangle,
                translation: Vector,
                _state: &mut dyn iced::advanced::widget::operation::Scrollable,
            ) {
                self.0.get_or_insert((bounds, content_bounds, translation));
            }
        }
        let mut read = Read::default();
        self.strip
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, &mut read);
        read.0
    }

    /// Scrolls the strip `dx` sideways (within its content).
    fn scroll_by(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, dx: f32) {
        struct By(Option<f32>);
        impl Operation for By {
            fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
                operate(self);
            }
            fn scrollable(
                &mut self,
                _id: Option<&iced::advanced::widget::Id>,
                bounds: Rectangle,
                content_bounds: Rectangle,
                _translation: Vector,
                state: &mut dyn iced::advanced::widget::operation::Scrollable,
            ) {
                if let Some(x) = self.0.take() {
                    state.scroll_by(
                        iced::widget::scrollable::AbsoluteOffset { x, y: 0.0 },
                        bounds,
                        content_bounds,
                    );
                }
            }
        }
        self.strip.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            &mut By(Some(dx)),
        );
    }
}

/// The arrow `cursor` is over in a strip at `bounds` with more beyond its
/// edges as `seen` says: −1 the left one, 1 the right.
fn edge_arrow_at(
    bounds: Rectangle,
    (left, right): (bool, bool),
    cursor: mouse::Cursor,
) -> Option<f32> {
    let at = cursor.position_over(bounds)?;
    if left && at.x < bounds.x + EDGE_ARROW_WIDTH {
        Some(-1.0)
    } else if right && at.x >= bounds.x + bounds.width - EDGE_ARROW_WIDTH {
        Some(1.0)
    } else {
        None
    }
}

/// The cursor the strip gets: none while it is over an arrow, which lies
/// over the strip's edge (the tab under it lit as if a press reached it);
/// a wheel's scroll has it still (see `update`).
fn strip_cursor(bounds: Rectangle, seen: (bool, bool), cursor: mouse::Cursor) -> mouse::Cursor {
    if edge_arrow_at(bounds, seen, cursor).is_some() {
        cursor.levitate()
    } else {
        cursor
    }
}

impl Widget<Message, Theme, Renderer> for EdgeFaded<'_> {
    fn size(&self) -> Size<Length> {
        self.strip.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.strip.as_widget().size_hint()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Seen>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Seen::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.strip)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.strip));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.strip
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.strip
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let seen = tree.state.downcast_ref::<Seen>().0;
        let arrow = edge_arrow_at(bounds, seen, cursor);
        if let (Some(way), Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))) =
            (arrow, event)
        {
            // A page: the strip less what its arrows and fades cover.
            let page = (bounds.width - 2.0 * (EDGE_ARROW_WIDTH + EDGE_FADE)).max(EDGE_ARROW_WIDTH);
            self.scroll_by(tree, layout, renderer, way * page);
            shell.capture_event();
        } else {
            // A wheel's or a trackpad's scroll over an arrow scrolls the
            // strip as over its tabs: without the pointer there, the strip
            // took none, where the user looks for more.
            let cursor = if matches!(event, Event::Mouse(mouse::Event::WheelScrolled { .. })) {
                cursor
            } else {
                strip_cursor(bounds, seen, cursor)
            };
            self.strip.as_widget_mut().update(
                &mut tree.children[0],
                event,
                layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
        if matches!(event, Event::Mouse(mouse::Event::CursorMoved { .. }))
            && arrow != tree.state.downcast_ref::<Seen>().1
        {
            // The arrow under the pointer lights.
            tree.state.downcast_mut::<Seen>().1 = arrow;
            shell.request_redraw();
        }
        // After the strip took the event: a scroll it made shows at once.
        let seen = self
            .read(tree, layout, renderer)
            .map_or((false, false), |(b, c, t)| more_beyond(b, c, t));
        let state = tree.state.downcast_mut::<Seen>();
        if state.0 != seen {
            state.0 = seen;
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::text::Renderer as _;
        use iced::advanced::Renderer as _;
        let seen = tree.state.downcast_ref::<Seen>().0;
        self.strip.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            strip_cursor(layout.bounds(), seen, cursor),
            viewport,
        );
        let (left, right) = seen;
        if !left && !right {
            return;
        }
        let bounds = layout.bounds();
        let Some(shown) = bounds.intersection(viewport) else {
            return;
        };
        // Over the tabs' text (a layer of its own: within one, quads draw
        // under text): opaque under the arrow, then in steps, clear
        // EDGE_FADE further in. (Over a fade's opaque end alone, the arrow
        // crossed the tab's faded letters.)
        renderer.with_layer(shown, |renderer| {
            let mut cover = |x: f32, width: f32, a: f32| {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle::new(
                            Point::new(x, bounds.y),
                            Size::new(width, bounds.height),
                        ),
                        border: Border::default(),
                        shadow: Shadow::default(),
                        snap: false,
                    },
                    alpha(self.background, a),
                );
            };
            let right_edge = bounds.x + bounds.width;
            if left {
                cover(bounds.x, EDGE_ARROW_WIDTH, 1.0);
            }
            if right {
                cover(right_edge - EDGE_ARROW_WIDTH, EDGE_ARROW_WIDTH, 1.0);
            }
            const STEPS: u16 = 12;
            let step = EDGE_FADE / f32::from(STEPS);
            for i in 0..STEPS {
                let a = 1.0 - (f32::from(i) + 0.5) / f32::from(STEPS);
                if left {
                    cover(bounds.x + EDGE_ARROW_WIDTH + f32::from(i) * step, step, a);
                }
                if right {
                    cover(
                        right_edge - EDGE_ARROW_WIDTH - f32::from(i + 1) * step,
                        step,
                        a,
                    );
                }
            }
            // The arrows; the one under the pointer lit.
            let hovered = edge_arrow_at(bounds, seen, cursor);
            let mut arrow = |icon: Icon, way: f32, x: f32| {
                renderer.fill_text(
                    iced::advanced::Text {
                        content: char::from(icon).to_string(),
                        bounds: Size::new(EDGE_ARROW_WIDTH, bounds.height),
                        size: iced::Pixels(EDGE_ARROW_SIZE),
                        line_height: iced::widget::text::LineHeight::Relative(1.0),
                        font: icons::FONT,
                        align_x: iced::advanced::text::Alignment::Center,
                        align_y: Vertical::Center,
                        shaping: iced::advanced::text::Shaping::Basic,
                        wrapping: Wrapping::None,
                    },
                    Point::new(x, bounds.center_y()),
                    if hovered == Some(way) {
                        Studio::TEXT_PRIMARY
                    } else {
                        Studio::TEXT_SECONDARY
                    },
                    shown,
                );
            };
            if left {
                arrow(Icon::ChevronLeft, -1.0, bounds.x + EDGE_ARROW_WIDTH / 2.0);
            }
            if right {
                arrow(
                    Icon::ChevronRight,
                    1.0,
                    bounds.x + bounds.width - EDGE_ARROW_WIDTH / 2.0,
                );
            }
        });
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let seen = tree.state.downcast_ref::<Seen>().0;
        if edge_arrow_at(layout.bounds(), seen, cursor).is_some() {
            return mouse::Interaction::Pointer;
        }
        self.strip.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.strip.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

// ------------------------------------------------------------ the shell

/// A 1 px line: across in `BORDER_SUBTLE` (between lanes), down in
/// `BORDER` (the header column's edge).
fn rule<'a>(horizontal: bool) -> Element<'a, Message> {
    if horizontal {
        container(Space::new())
            .style(fill(Studio::BORDER_SUBTLE))
            .width(Length::Fill)
            .height(1)
            .into()
    } else {
        container(Space::new())
            .style(fill(Studio::BORDER))
            .width(1)
            .height(Length::Fill)
            .into()
    }
}

/// One lane: what its header cell holds, its body, and its height (its
/// 1 px bottom line included).
pub struct LanePart<'a> {
    pub header: Element<'a, Message>,
    pub body: Element<'a, Message>,
    pub height: f32,
}

impl<'a> LanePart<'a> {
    /// The lane on its own: its header cell beside its body.
    pub fn row(self) -> Element<'a, Message> {
        row![
            header_cell(self.header, self.height),
            body_cell(self.body, self.height)
        ]
        .width(Length::Fill)
        .height(self.height)
        .into()
    }
}

/// A header cell: `content` padded 8 / 10 / 10 / 14 on `PANEL`, `height`
/// tall, the header column's `BORDER` line down its right and a
/// `BORDER_SUBTLE` line under it.
fn header_cell<'a>(content: Element<'a, Message>, height: f32) -> Element<'a, Message> {
    container(column![
        row![
            container(content)
                .padding(Padding {
                    top: 8.0,
                    right: 10.0,
                    bottom: 10.0,
                    left: 14.0,
                })
                .width(Length::Fill)
                .height(Length::Fill)
                .clip(true),
            rule(false),
        ]
        .height(Length::Fill),
        rule(true),
    ])
    .width(TRACK_HEADER_W)
    .height(height)
    .style(fill(Studio::PANEL))
    .into()
}

/// A lane's body, clipped to its box, `height` tall with a `BORDER_SUBTLE`
/// line under it.
fn body_cell<'a>(body: Element<'a, Message>, height: f32) -> Element<'a, Message> {
    column![
        container(body)
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true),
        rule(true),
    ]
    .width(Length::Fill)
    .height(height)
    .into()
}

/// A header cell's line of text: 11 px, tabular figures, in `color`.
fn header_text<'a>(
    s: String,
    color: Color,
) -> crate::ui::core::widgets::studio_text::StudioText<'a> {
    studio_text(s)
        .size(type_scale::LABEL)
        .line_height(iced::Pixels(type_scale::LINE))
        .tabular()
        .color(color)
        .wrapping(Wrapping::None)
}

/// A header cell's content: the lane's `name` (11 px `TEXT_SECONDARY`) and,
/// under it, an optional `meta` line (11 px `TEXT_FAINT`).
pub fn lane_header<'a>(name: &str, meta: Option<String>) -> Element<'a, Message> {
    let mut content = column![header_text(name.to_string(), Studio::TEXT_SECONDARY)].spacing(2);
    if let Some(meta) = meta {
        content = content.push(header_text(meta, Studio::TEXT_FAINT));
    }
    content.into()
}

/// A short lane's header content: its `name` and `meta` on one line.
pub fn lane_header_inline<'a>(name: &str, meta: String) -> Element<'a, Message> {
    row![
        header_text(name.to_string(), Studio::TEXT_SECONDARY),
        header_text(meta, Studio::TEXT_FAINT),
    ]
    .spacing(6)
    .into()
}

/// A lane's well (`DESIGN.md`: `WELL`) filling its slot.
fn well_fill<'a>() -> Element<'a, Message> {
    container(Space::new())
        .width(Length::Fill)
        .height(Length::Fill)
        .style(fill(Studio::WELL))
        .into()
}

/// A lane's hint: an 11 px `TEXT_FAINT` line centred on its well.
pub fn well_hint<'a, M: 'a>(label: impl Into<String>) -> Element<'a, M> {
    container(iced::widget::center(
        text(label.into())
            .size(type_scale::LABEL)
            .color(Studio::TEXT_FAINT),
    ))
    .width(Length::Fill)
    .height(Length::Fill)
    .style(fill(Studio::WELL))
    .into()
}

/// A timeline lane's hint (`label`, as [`well_hint`] draws it) with the
/// playhead down the lane, as the lane draws it with its analysis: the
/// lanes of a take with no audio drew none, while the loop's band crossed
/// them. The playhead breaks around the hint ([`HintPlayhead`]).
pub(crate) fn hint_with_playhead<'a, M: 'a>(
    label: &str,
    position_ms: i64,
    dur: i64,
    start_ms: i64,
) -> Element<'a, M> {
    stack![
        well_hint(label),
        hint_playhead(label, position_ms, dur, start_ms),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// The playhead of [`hint_with_playhead`], over a lane's own `label`.
pub(crate) fn hint_playhead<'a, M: 'a>(
    label: &str,
    position_ms: i64,
    dur: i64,
    start_ms: i64,
) -> Element<'a, M> {
    canvas_widget(HintPlayhead {
        label: label.to_string(),
        position_ms,
        dur,
        start_ms,
    })
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// How far the playhead stops either side of a hint.
const HINT_CLEARANCE: f32 = 4.0;

/// The playhead over a lane's hint ([`hint_with_playhead`]): a 1 px line as
/// `PlayheadPainter` draws it, broken where it would cross the hint, which
/// [`well_hint`] centres in the lane.
struct HintPlayhead {
    label: String,
    position_ms: i64,
    dur: i64,
    start_ms: i64,
}

#[cfg(test)]
thread_local! {
    /// How many times a lane's hint was measured, on this thread.
    pub(crate) static HINT_MEASURES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Where [`well_hint`] lays `label` out in a lane of `size`: centred.
pub(crate) fn hint_box(label: &str, size: Size) -> Rectangle {
    #[cfg(test)]
    HINT_MEASURES.with(|n| n.set(n.get() + 1));
    let (_, text) = crate::ui::core::widgets::studio_text::line(
        label,
        type_scale::LABEL,
        text::LineHeight::default(),
        font::REGULAR,
        false,
    );
    Rectangle::new(
        Point::new(
            (size.width - text.width) / 2.0,
            (size.height - text.height) / 2.0,
        ),
        text,
    )
}

impl<M> canvas::Program<M> for HintPlayhead {
    /// The hint's box, with the label and the lane size it was measured
    /// for: the playhead moves on every frame of playback, the hint does
    /// not, and measuring it shaped the hint again under the font system's
    /// lock, three times a frame for each empty take folded out.
    type State =
        Drawn<std::cell::RefCell<Option<(String, Size, Rectangle)>>, Option<(f32, Rectangle)>>;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        use crate::ui::core::widgets::waveform_painter::{crisp, line_runs, playhead_x};
        let size = bounds.size();
        let w = f64::from(bounds.width);
        let line = playhead_x(self.position_ms, self.start_ms, self.dur, w).map(|x| {
            let mut kept = state.borrow_mut();
            let hint = match &*kept {
                Some((label, at, hint)) if *label == self.label && *at == size => *hint,
                _ => {
                    let hint = hint_box(&self.label, size);
                    *kept = Some((self.label.clone(), size, hint));
                    hint
                }
            };
            (crisp(x as f32), hint)
        });
        vec![state.cache.draw(renderer, size, line, |frame| {
            let Some((x, hint)) = line else {
                return;
            };
            for (top, bottom) in line_runs(x, size.height, &[hint], HINT_CLEARANCE) {
                frame.stroke(
                    &Path::line(Point::new(x, top), Point::new(x, bottom)),
                    Stroke::default()
                        .with_color(Studio::PLAYHEAD)
                        .with_width(1.0),
                );
            }
        })]
    }
}

/// `PlayheadLayer(position, timelineDurationMs, startMs: viewStartMs, color:
/// Studio.playhead)`: its own canvas, taking no input.
fn playhead_layer<'a>(position_ms: i64, dur: i64, view_start: i64) -> Element<'a, Message> {
    canvas_widget(PlayheadPainter {
        position_ms,
        timeline_duration_ms: dur,
        color: Studio::PLAYHEAD,
        show_head: false,
        start_ms: view_start,
    })
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

// ----------------------------------------------------- spectrogram lane

/// The hint of a spectrogram lane whose take has no spectrogram.
pub const NO_SPECTROGRAM_HINT: &str = "Spectrogram is available for recorded WAV takes.";

/// The hint of a power lane whose take has no spectrogram.
pub const NO_POWER_HINT: &str = "Power spectrum is available for recorded WAV takes.";

/// The hint of a loudness lane whose take has no metrics.
pub const NO_LOUDNESS_HINT: &str = "Loudness is available for recorded WAV takes.";

/// What every view says of a take of nothing but silence (macOS with the
/// microphone not allowed).
pub const SILENT_HINT: &str = "This recording is silent.";

/// A lane's hint while its analysis computes.
pub const ANALYZING_HINT: &str = "Analyzing…";

/// The hint of a take with no audio (its only clip deleted, or an empty
/// take) in its own lane, in its analysis lanes and in the dock: the "available for recorded WAV takes" hints
/// read as a format problem.
pub const NO_AUDIO_HINT: &str = "No audio in this take yet.";

/// `SpectrogramLane`: a take's spectrogram, time-aligned under its waveform.
/// `image` is the take's [`LaneImage`] (nothing is drawn until it renders,
/// nor while it is another spectrogram's).
pub fn spectrogram_lane<'a>(
    track: &AudioTrack,
    timeline_duration_ms: i64,
    view_start_ms: i64,
    position_ms: i64,
    loading: bool,
    spectrogram: Option<Arc<Spectrogram>>,
    image: Option<&'a LaneImage>,
) -> Element<'a, Message> {
    spectrogram_part(
        track,
        timeline_duration_ms,
        view_start_ms,
        position_ms,
        loading,
        spectrogram,
        false,
        image,
        None,
    )
    .row()
}

/// The spectrogram lane's [`LanePart`] (its header reads the top of its
/// frequency axis). One of a `silent` take was an empty plot without a word,
/// as was its power lane.
#[allow(clippy::too_many_arguments)]
fn spectrogram_part<'a>(
    track: &AudioTrack,
    timeline_duration_ms: i64,
    view_start_ms: i64,
    position_ms: i64,
    loading: bool,
    spectrogram: Option<Arc<Spectrogram>>,
    silent: bool,
    image: Option<&'a LaneImage>,
    why_none: Option<NoAnalysis>,
) -> LanePart<'a> {
    let top_khz = spectrogram
        .as_ref()
        .filter(|_| !loading && !silent)
        .map(|spec| format!("Up to {} kHz", round_to_i64(spec.max_hz / 1000.0)));
    let hint =
        |label: &str| hint_with_playhead(label, position_ms, timeline_duration_ms, view_start_ms);
    let body = if !track.has_clip() {
        hint(NO_AUDIO_HINT)
    } else if loading {
        hint(ANALYZING_HINT)
    } else if silent {
        hint(SILENT_HINT)
    } else if let Some(spec) = spectrogram {
        let dur = timeline_duration_ms;
        let (track_start, track_dur) = (track.start_ms(), track.duration_ms());
        // The image of another spectrogram must not stand in for this one.
        let image = image.filter(|i| i.shows(&spec));
        responsive(move |size| {
            let (left, width) = take_box(
                track_start,
                track_dur,
                dur,
                view_start_ms,
                f64::from(size.width),
            );
            let take_image = match image {
                Some(i) => i.image.view(track_dur),
                None => Space::new().width(Length::Fill).height(Length::Fill).into(),
            };
            // This box spans the take, so the image places its columns on
            // the take's own time axis inside it.
            let take = container(stack![
                take_image,
                canvas_widget(FrequencyGridPainter::new(spec.max_hz))
                    .width(Length::Fill)
                    .height(Length::Fill),
            ])
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true);
            Element::from(
                container(stack![
                    well_fill(),
                    Placed::new(take, left as f32, 0.0, 0.0).width(width as f32),
                    playhead_layer(position_ms, dur, view_start_ms),
                ])
                .width(Length::Fill)
                .height(Length::Fill)
                .clip(true),
            )
        })
        .into()
    } else {
        hint(&no_analysis_hint(why_none, NO_SPECTROGRAM_HINT))
    };
    LanePart {
        header: lane_header("Spectrogram", top_khz),
        body,
        height: PITCH_LANE_HEIGHT,
    }
}

// ---------------------------------------------------------- power lane

/// The column and formants the power lane draws for the playhead at
/// `position_ms` over a take placed at `track_start_ms` for
/// `track_duration_ms` (`_PlayheadPowerPainter.paint`). Outside the take
/// nothing is playing: an empty column (an empty spectrum) and no formants,
/// rather than the take's first/last frame (a stale edge).
pub fn playhead_power(
    position_ms: i64,
    track_start_ms: i64,
    track_duration_ms: i64,
    spectrogram: &Spectrogram,
    metrics: Option<&VoiceMetrics>,
) -> (Arc<[f32]>, Vec<f64>) {
    let ms = position_ms.wrapping_sub(track_start_ms);
    let in_span = ms >= 0 && ms <= track_duration_ms;
    let seconds = ms as f64 / 1000.0;
    let mut formants = Vec::new();
    if let Some(m) = metrics.filter(|m| in_span && m.frames > 0) {
        let fr = m.frame_at_time(seconds);
        let at = |c: &[f32]| c.get(fr).map_or(f64::NAN, |&v| f64::from(v));
        formants = vec![at(&m.f1), at(&m.f2), at(&m.f3)];
    }
    let column: Arc<[f32]> = if in_span {
        Arc::from(spectrogram.column_at_time(seconds))
    } else {
        Arc::from(Vec::new())
    };
    (column, formants)
}

/// `PowerLane`: the instantaneous power spectrum at the playhead (frequency
/// X-axis — not time-aligned, like the dock's), with the take's formants
/// marked. It follows the playhead: each view draws the column under it (the
/// rest of the lanes keep their caches; see the module docs).
pub fn power_lane<'a>(
    track: &AudioTrack,
    position_ms: i64,
    loading: bool,
    spectrogram: Option<&Spectrogram>,
    metrics: Option<&VoiceMetrics>,
) -> Element<'a, Message> {
    power_part(
        track,
        position_ms,
        loading,
        spectrogram,
        metrics,
        false,
        None,
    )
    .row()
}

/// The power lane's [`LanePart`].
fn power_part<'a>(
    track: &AudioTrack,
    position_ms: i64,
    loading: bool,
    spectrogram: Option<&Spectrogram>,
    metrics: Option<&VoiceMetrics>,
    silent: bool,
    why_none: Option<NoAnalysis>,
) -> LanePart<'a> {
    let body = if !track.has_clip() {
        well_hint(NO_AUDIO_HINT)
    } else if loading {
        well_hint(ANALYZING_HINT)
    } else if silent {
        well_hint(SILENT_HINT)
    } else if let Some(spec) = spectrogram {
        let (column, formants) = playhead_power(
            position_ms,
            track.start_ms(),
            track.duration_ms(),
            spec,
            metrics,
        );
        let mut painter = PowerSpectrumPainter::new(column, spec.bin_hz(), spec.max_hz);
        painter.formants = formants;
        container(
            canvas_widget(painter)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(fill(Studio::WELL))
        .into()
    } else {
        well_hint(no_analysis_hint(why_none, NO_POWER_HINT))
    };
    LanePart {
        header: lane_header("Power spectrum", Some("At the playhead".to_string())),
        body,
        height: PITCH_LANE_HEIGHT,
    }
}

// -------------------------------------------------------- loudness lane

/// `LoudnessLane`: the take's loudness (RMS dBFS) envelope — the dynamics /
/// phrasing curve, time-aligned under the waveform.
pub fn loudness_lane<'a>(
    track: &AudioTrack,
    timeline_duration_ms: i64,
    view_start_ms: i64,
    position_ms: i64,
    loading: bool,
    metrics: Option<Arc<VoiceMetrics>>,
) -> Element<'a, Message> {
    loudness_part(
        track,
        Studio::track_color(0),
        timeline_duration_ms,
        view_start_ms,
        position_ms,
        loading,
        metrics,
        None,
    )
    .row()
}

/// The loudness lane's [`LanePart`]: the envelope in the take's `color`,
/// its header reading the take's peak.
#[allow(clippy::too_many_arguments)]
fn loudness_part<'a>(
    track: &AudioTrack,
    color: Color,
    timeline_duration_ms: i64,
    view_start_ms: i64,
    position_ms: i64,
    loading: bool,
    metrics: Option<Arc<VoiceMetrics>>,
    why_none: Option<NoAnalysis>,
) -> LanePart<'a> {
    let peak = metrics
        .as_ref()
        .filter(|m| !loading && m.frames > 0)
        .and_then(loudness_peak_of)
        .map(|db| format!("Peak {} dB", signed_db(db)));
    let hint =
        |label: &str| hint_with_playhead(label, position_ms, timeline_duration_ms, view_start_ms);
    let body = match metrics {
        _ if !track.has_clip() => hint(NO_AUDIO_HINT),
        _ if loading => hint(ANALYZING_HINT),
        Some(m) if is_silent(&m) => hint(SILENT_HINT),
        Some(m) if m.frames > 0 => stack![
            well_fill(),
            TakeLoudness {
                painter: LoudnessLanePainter {
                    metrics: m,
                    timeline_duration_ms,
                    start_ms: track.start_ms(),
                    view_start_ms,
                },
                color,
            }
            .view(),
            playhead_layer(position_ms, timeline_duration_ms, view_start_ms),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into(),
        _ => hint(&no_analysis_hint(why_none, NO_LOUDNESS_HINT)),
    };
    LanePart {
        header: lane_header("Loudness", peak),
        body,
        height: PITCH_LANE_HEIGHT,
    }
}

/// A level in whole dB with a true minus sign: `−12`, `0`.
pub fn signed_db(db: f64) -> String {
    let r = round_to_i64(db);
    if r < 0 {
        format!("−{}", r.unsigned_abs())
    } else {
        r.to_string()
    }
}

// Per-take memo of the loudest finite frame (Dart's `Expando`): found once
// per take rather than on every paint, which a pan, a zoom or a follow page
// flip asks of each loudness view (some 56k frames for a 10-minute take).
// Metrics are never mutated once computed (see the memos in pitch_lane), so
// identity is the key, held weakly so the entry goes with its take.
static PEAK_MEMO: Mutex<Vec<(Weak<VoiceMetrics>, Option<f64>)>> = Mutex::new(Vec::new());

/// The loudest finite frame of `m`'s loudness, or `None` for a take of
/// nothing but silence ([`VoiceMetrics::loudest`]): computed once per take.
pub fn loudness_peak_of(m: &Arc<VoiceMetrics>) -> Option<f64> {
    let mut table = PEAK_MEMO.lock().unwrap_or_else(|e| e.into_inner());
    table.retain(|(k, _)| k.strong_count() > 0);
    if let Some((_, peak)) = table
        .iter()
        .find(|(k, _)| std::ptr::addr_eq(k.as_ptr(), Arc::as_ptr(m)))
    {
        return *peak;
    }
    let peak = m.loudest();
    table.push((Arc::downgrade(m), peak));
    peak
}

/// Whether `m` is of a recording of nothing but silence.
pub fn is_silent(m: &Arc<VoiceMetrics>) -> bool {
    m.frames > 0 && loudness_peak_of(m).is_none()
}

/// What [`LoudnessLanePainter`] draws: the filled areas (each a closed
/// polygon, down to the lane's bottom at either end) and the envelope's
/// top-line runs. One of each per run of finite frames: a multi-clip take's
/// aggregate metrics carry NaN frames in the gaps between clips, which must
/// break the envelope instead of feeding NaN points into it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LoudnessShape {
    pub areas: Vec<Vec<(f64, f64)>>,
    pub lines: Vec<Vec<(f64, f64)>>,
}

/// `LoudnessLanePainter`: the loudness envelope as a filled area and a top
/// line, on its look's [`LoudnessScale`]. `start_ms` places the take's
/// frames on the timeline; `view_start_ms` is the absolute time at the
/// viewport's left. Drawn on its own (the dock's dynamics view) in the
/// accent, on the dBFS scale; the take's loudness lane draws it as a
/// [`TakeLoudness`], auto-ranged to the take's peak.
#[derive(Debug, Clone)]
pub struct LoudnessLanePainter {
    pub metrics: Arc<VoiceMetrics>,
    pub timeline_duration_ms: i64,
    pub start_ms: i64,
    pub view_start_ms: i64,
}

/// The dB window a loudness envelope is drawn in, bottom to top.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LoudnessScale {
    /// [`LOUDNESS_RANGE_DB`] under the take's peak: a take's lane, which
    /// reads the take's own rise and fall.
    UnderPeak,
    /// From `floor` to `top` dBFS whatever the take's level, a level past
    /// either end held to it.
    Dbfs { floor: f64, top: f64 },
}

/// How a loudness envelope is drawn: its colour, the area's and the line's
/// opacity, the line's width and whether it turns with round joins,
/// whether faint guides mark every 12 dB under the peak (on
/// [`LoudnessScale::UnderPeak`]), and its scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoudnessLook {
    pub color: Color,
    pub area: f32,
    pub line: f32,
    pub width: f32,
    pub round: bool,
    pub guides: bool,
    pub scale: LoudnessScale,
}

impl LoudnessLook {
    /// [`LoudnessLanePainter`]'s own: the accent, 18 % / 85 %, 1.5 px, on
    /// the Dynamics tab's dBFS scale ([`DYNAMICS_DBFS`]), whose guides and
    /// labels the tab draws. Ranged to the take's peak, a quiet take and a
    /// loud one each touched the top, on no scale the tab said, over a span
    /// bar on −60…0 dBFS.
    pub const ACCENT: LoudnessLook = LoudnessLook {
        color: Studio::ACCENT,
        area: 0.18,
        line: 0.85,
        width: 1.5,
        round: false,
        guides: false,
        scale: LoudnessScale::Dbfs {
            floor: DYNAMICS_DBFS.0,
            top: DYNAMICS_DBFS.1,
        },
    };

    /// A take's loudness lane (`DESIGN.md`: thin lines, muted fills): the
    /// take's `color`, 12 % / 90 %, 1.2 px, with the guides, ranged to the
    /// take's peak.
    pub fn lane(color: Color) -> LoudnessLook {
        LoudnessLook {
            color,
            area: 0.12,
            line: 0.9,
            width: 1.2,
            round: true,
            guides: true,
            scale: LoudnessScale::UnderPeak,
        }
    }
}

/// A take's loudness lane envelope: [`LoudnessLanePainter`] in
/// [`LoudnessLook::lane`].
#[derive(Debug, Clone)]
pub struct TakeLoudness {
    pub painter: LoudnessLanePainter,
    pub color: Color,
}

impl TakeLoudness {
    /// The painter as a canvas filling the parent, cached as
    /// [`LoudnessLanePainter`]'s is.
    pub fn view<'a, M: 'a>(self) -> Element<'a, M> {
        canvas_widget(self)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

impl<M> canvas::Program<M> for TakeLoudness {
    type State = KeyedCache<LoudnessKey>;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let p = &self.painter;
        let key = (
            Same(Arc::clone(&p.metrics)),
            [p.timeline_duration_ms, p.start_ms, p.view_start_ms],
            crate::ui::core::widgets::painter::color_key(self.color),
        );
        let size = bounds.size();
        vec![state.draw(renderer, size, key, |frame| {
            #[cfg(test)]
            LOUDNESS_RECORDS.with(|n| n.set(n.get() + 1));
            p.draw_into(frame, size, LoudnessLook::lane(self.color));
        })]
    }
}

/// The loudest frame of a step across a drawing ([`curve_step`]): when it is
/// on the timeline, and how loud.
struct Peak {
    step: i64,
    ms: f64,
    db: f64,
}

/// Frames with no silence between them: when the first and the last are, and
/// the loudest of each step they reach across.
struct Run {
    first_ms: f64,
    last_ms: f64,
    peaks: Vec<Peak>,
}

impl LoudnessLanePainter {
    /// The shape in a `size` box, as a take's lane draws it
    /// ([`LoudnessScale::UnderPeak`]); see [`LoudnessLanePainter::shape_on`].
    pub fn shape(&self, size: Size) -> Option<LoudnessShape> {
        self.shape_on(size, LoudnessScale::UnderPeak)
    }

    /// The shape in a `size` box on `scale`; `None` when it draws nothing
    /// (no timeline, no frames, nothing finite in view or at all).
    pub fn shape_on(&self, size: Size, scale: LoudnessScale) -> Option<LoudnessShape> {
        let dur = self.timeline_duration_ms;
        let m = self.metrics.as_ref();
        if dur <= 0 || m.frames == 0 {
            return None;
        }
        // The window's floor and how many dB it spans.
        let (floor, range) = match scale {
            LoudnessScale::UnderPeak => {
                let peak = loudness_peak_of(&self.metrics)?;
                (peak - LOUDNESS_RANGE_DB, LOUDNESS_RANGE_DB)
            }
            LoudnessScale::Dbfs { floor, top } if top > floor => (floor, top - floor),
            LoudnessScale::Dbfs { .. } => return None,
        };
        let (w, h) = (f64::from(size.width), f64::from(size.height));
        let x_of = |ms: f64| (ms - self.view_start_ms as f64) / dur as f64 * w;
        let y_of = |db: f64| (1.0 - clamp_f64((db - floor) / range, 0.0, 1.0)) * h;

        // Of the frames of each step across the drawing the loudest, the most
        // an envelope can show there. The steps are the timeline's, not the
        // box's: the envelope keeps its shape as it is scrolled.
        let mut runs: Vec<Run> = Vec::new();
        let mut silent = true;
        // Only the frames that can reach the (clipped) box: zoomed in on a
        // long take, the path would otherwise run through every frame of it.
        let window =
            lane_visible_frames(m, self.start_ms, self.view_start_ms, dur, w, LANE_MARGIN_PX);
        for fr in window.first..=window.last {
            let db = m
                .loudness
                .get(fr as usize)
                .map_or(f64::NAN, |&v| f64::from(v));
            if !db.is_finite() {
                silent = true;
                continue;
            }
            let ms = self.start_ms as f64 + m.time_of_frame(fr) * 1000.0;
            let step = curve_step(ms / dur as f64 * w);
            let peak = Peak { step, ms, db };
            match runs.last_mut() {
                // A silence shorter than a step is not to be seen either.
                Some(run) if !silent || run.peaks.last().is_some_and(|p| p.step == step) => {
                    run.last_ms = ms;
                    match run.peaks.last_mut() {
                        Some(last) if last.step == step => {
                            if db > last.db {
                                *last = peak;
                            }
                        }
                        _ => run.peaks.push(peak),
                    }
                }
                _ => runs.push(Run {
                    first_ms: ms,
                    last_ms: ms,
                    peaks: vec![peak],
                }),
            }
            silent = false;
        }

        let mut shape = LoudnessShape::default();
        for run in runs {
            let line: Vec<_> = (run.peaks.iter())
                .map(|peak| (x_of(peak.ms), y_of(peak.db)))
                .collect();
            let mut area = Vec::with_capacity(line.len() + 2);
            area.push((x_of(run.first_ms), h));
            area.extend(&line);
            area.push((x_of(run.last_ms), h));
            shape.areas.push(area);
            shape.lines.push(line);
        }
        if shape.lines.is_empty() {
            return None;
        }
        Some(shape)
    }

    /// The painter as a canvas filling the parent, its drawing cached until
    /// what it shows changes (`shouldRepaint`).
    pub fn view<'a, M: 'a>(self) -> Element<'a, M> {
        canvas_widget(self)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    /// Draws the shape into `frame` (which clips to its box: zoomed in, most
    /// of the envelope maps outside it, and would paint over the
    /// track-header column; see the pitch lane).
    fn draw_into(&self, frame: &mut Frame, size: Size, look: LoudnessLook) {
        let Some(shape) = self.shape_on(size, look.scale) else {
            return;
        };
        let polyline = |runs: &[Vec<(f64, f64)>], close: bool| {
            Path::new(|b| {
                for run in runs {
                    let mut points = run.iter();
                    if let Some(&(x, y)) = points.next() {
                        b.move_to(Point::new(x as f32, y as f32));
                    }
                    for &(x, y) in points {
                        b.line_to(Point::new(x as f32, y as f32));
                    }
                    if close {
                        b.close();
                    }
                }
            })
        };
        // The guides: −12, −24 and −36 dB under the peak.
        if look.guides {
            for step in 1..4 {
                let y =
                    (f64::from(step) * 12.0 / LOUDNESS_RANGE_DB * f64::from(size.height)) as f32;
                let y = y.floor() + 0.5;
                frame.stroke(
                    &Path::line(Point::new(0.0, y), Point::new(size.width, y)),
                    Stroke::default().with_color(Studio::GRID).with_width(1.0),
                );
            }
        }
        frame.fill(&polyline(&shape.areas, true), alpha(look.color, look.area));
        let stroke = Stroke::default()
            .with_color(alpha(look.color, look.line))
            .with_width(look.width);
        frame.stroke(
            &polyline(&shape.lines, false),
            if look.round {
                stroke.with_line_join(canvas::LineJoin::Round)
            } else {
                stroke
            },
        );
    }
}

#[cfg(test)]
thread_local! {
    /// How many times a loudness envelope recorded its geometry, on this
    /// thread.
    pub(crate) static LOUDNESS_RECORDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What a loudness layer was drawn for (`shouldRepaint`).
type LoudnessKey = (Same<VoiceMetrics>, [i64; 3], [u32; 4]);

impl<M> canvas::Program<M> for LoudnessLanePainter {
    type State = KeyedCache<LoudnessKey>;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let key = (
            Same(Arc::clone(&self.metrics)),
            [self.timeline_duration_ms, self.start_ms, self.view_start_ms],
            crate::ui::core::widgets::painter::color_key(LoudnessLook::ACCENT.color),
        );
        let size = bounds.size();
        vec![state.draw(renderer, size, key, |frame| {
            #[cfg(test)]
            LOUDNESS_RECORDS.with(|n| n.set(n.get() + 1));
            self.draw_into(frame, size, LoudnessLook::ACCENT);
        })]
    }
}

// --------------------------------------------------------- marker lanes

/// Visual styling for a marker lane's chips (`_MarkerStyle`): small,
/// crisp, radius 4, an 11 px label after a 10 px glyph — notes neutral,
/// techniques in the take's colour.
#[derive(Debug, Clone, Copy)]
pub struct MarkerStyle {
    pub glyph: Glyph,
    pub icon_color: Color,
    pub fill: Color,
    pub border: Color,
    pub label_color: Color,
    pub label_font: iced::Font,
    /// Its labels are names (a technique's), cut in the middle where too
    /// long, as names are everywhere, so their ends still tell them apart
    /// ("An Absurdly…Alpha", "An Absurdly…Beta"); else a note's text, cut
    /// at its end.
    pub names: bool,
}

impl MarkerStyle {
    /// `_MarkerStyle.note`: a `CONTROL` chip, its note glyph
    /// `TEXT_SECONDARY`.
    pub const NOTE: MarkerStyle = MarkerStyle {
        glyph: glyphs::NOTE,
        icon_color: Studio::TEXT_SECONDARY,
        fill: Studio::CONTROL,
        border: Studio::BORDER_STRONG,
        label_color: Studio::TEXT_PRIMARY,
        label_font: font::REGULAR,
        names: false,
    };

    /// `_MarkerStyle.technique`: the take's `color` at 16 % with a 40 %
    /// outline, its glyph in the colour, the label medium.
    pub fn technique(color: Color) -> MarkerStyle {
        MarkerStyle {
            glyph: glyphs::PULSE,
            icon_color: color,
            fill: alpha(color, 0.16),
            border: alpha(color, 0.4),
            label_color: Studio::TEXT_PRIMARY,
            label_font: font::MEDIUM,
            names: true,
        }
    }

    /// The style faint: for a marker of a technique deleted from the
    /// library, which is not the technique a newer one of its name is.
    pub fn faint(self) -> MarkerStyle {
        MarkerStyle {
            icon_color: faded(self.icon_color, 0.45),
            fill: faded(self.fill, 0.45),
            border: faded(self.border, 0.45),
            label_color: Studio::TEXT_FAINT,
            ..self
        }
    }
}

/// One marker to render on a marker lane (`_LaneItem`) — a point (when
/// `end_ms` is `None`) or a range. Decouples the lane from the note and
/// technique models.
#[derive(Debug, Clone)]
pub struct LaneItem {
    /// The note's or the marker's id.
    pub id: String,
    pub start_ms: i64,
    pub end_ms: Option<i64>,
    pub label: String,
    pub on_tap: Message,
    /// What a right-click on it reports.
    pub on_menu: Message,
    /// What it marks is gone (a technique deleted from the library): its
    /// chip is faint and says this under the pointer.
    pub gone: Option<&'static str>,
}

impl LaneItem {
    /// What a click and a right-click on its chip report.
    fn reports(&self) -> Reports {
        Reports {
            click: self.on_tap.clone(),
            right_click: self.on_menu.clone(),
        }
    }

    pub fn is_range(&self) -> bool {
        self.end_ms.is_some_and(|e| e > self.start_ms)
    }
}

/// `NotesLane`: a dedicated marker track for the take's notes — point
/// pills / range bars at their timeline positions (tap one to edit,
/// [`Message::EditNote`]; right-click it for its menu,
/// [`Message::NoteMenu`]). Tap empty space to add a point at that spot; drag
/// across the lane to add a note spanning that range
/// ([`Message::AddNote`]).
pub fn notes_lane<'a>(
    track: &AudioTrack,
    timeline_duration_ms: i64,
    view_start_ms: i64,
    position_ms: i64,
) -> Element<'a, Message> {
    notes_part(track, timeline_duration_ms, view_start_ms, position_ms).row()
}

/// "1 note", "3 notes": a marker lane header's count.
fn count_of(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The notes lane's [`LanePart`].
fn notes_part<'a>(
    track: &AudioTrack,
    timeline_duration_ms: i64,
    view_start_ms: i64,
    position_ms: i64,
) -> LanePart<'a> {
    let items = track
        .notes
        .iter()
        .map(|n| LaneItem {
            id: n.id.clone(),
            start_ms: n.position_ms,
            end_ms: n.end_ms,
            label: n.content.clone(),
            on_tap: Message::EditNote(n.id.clone()),
            on_menu: Message::NoteMenu(n.id.clone()),
            gone: None,
        })
        .collect();
    marker_lane(
        lane_header_inline("Notes", count_of(track.notes.len(), "note", "notes")),
        MarkerStyle::NOTE,
        items,
        timeline_duration_ms,
        view_start_ms,
        position_ms,
        Lane::Notes,
    )
}

/// `TechniqueLane`: a sub-lane mirroring [`notes_lane`] whose markers
/// reference techniques from the library. Tap empty space to add one (after
/// picking) at that spot; drag to add one spanning a range
/// ([`Message::AddTechnique`]); tap a marker to edit or remove it
/// ([`Message::EditTechnique`]).
pub fn technique_lane<'a>(
    track: &AudioTrack,
    timeline_duration_ms: i64,
    view_start_ms: i64,
    position_ms: i64,
) -> Element<'a, Message> {
    technique_part(
        track,
        None,
        Studio::track_color(0),
        timeline_duration_ms,
        view_start_ms,
        position_ms,
    )
    .row()
}

/// The technique lane's [`LanePart`], its chips in the take's `color`, each
/// by its technique's name now (`names`; without, the name it was made
/// with), faint for a technique deleted from the library.
fn technique_part<'a>(
    track: &AudioTrack,
    names: Option<&TechniqueNames>,
    color: Color,
    timeline_duration_ms: i64,
    view_start_ms: i64,
    position_ms: i64,
) -> LanePart<'a> {
    let unread = TechniqueNames::default();
    let names = names.unwrap_or(&unread);
    let items = track
        .technique_markers
        .iter()
        .map(|m| {
            let name = names.of(m);
            LaneItem {
                id: m.id.clone(),
                start_ms: m.position_ms,
                end_ms: m.end_ms,
                label: name.name.to_string(),
                on_tap: Message::EditTechnique(m.id.clone()),
                on_menu: Message::EditTechnique(m.id.clone()),
                gone: name.deleted.then_some(DELETED_TECHNIQUE),
            }
        })
        .collect();
    marker_lane(
        lane_header_inline(
            "Techniques",
            count_of(track.technique_markers.len(), "marker", "markers"),
        ),
        MarkerStyle::technique(color),
        items,
        timeline_duration_ms,
        view_start_ms,
        position_ms,
        Lane::Technique,
    )
}

/// Which lane a marker lane is: what its taps and drags add.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lane {
    Notes,
    Technique,
}

impl Lane {
    /// `onAdd(startMs, endMs)`.
    fn add(self, start_ms: i64, end_ms: Option<i64>) -> Message {
        match self {
            Lane::Notes => Message::AddNote { start_ms, end_ms },
            Lane::Technique => Message::AddTechnique { start_ms, end_ms },
        }
    }

    /// What the chip of the marker `id` is called (`focus_ring::Stop::named`),
    /// a cluster's by its first: another one's has its place in the lane once
    /// it has left the view, and the keyboard's ring went on to that.
    fn chip(self, id: &str) -> String {
        match self {
            Lane::Notes => format!("note chip {id}"),
            Lane::Technique => format!("technique chip {id}"),
        }
    }

    /// A tap on a cluster of `ids`.
    fn cluster(self, ids: Vec<String>) -> Message {
        match self {
            Lane::Notes => Message::NoteCluster(ids),
            Lane::Technique => Message::TechniqueCluster(ids),
        }
    }
}

/// A cluster pill's width for `count` points, its label set in `font`:
/// its glyph, the glyph's 5 px gap and the count as the label lays it out,
/// in the chip's padding. What [`point_groups`] groups by, so that it is
/// the width [`chip_places`] then places the pill at: grouped by a
/// two-figure count, a "2" pill took in a point it would have been drawn
/// clear of, and a "100" pill ran over the point after it.
pub fn cluster_width(count: usize, font: iced::Font) -> f32 {
    let figures = crate::ui::core::widgets::studio_text::line_width(
        &count.to_string(),
        type_scale::LABEL,
        font,
    );
    CHIP_ICON_ONLY + 5.0 + figures
}

/// Which point chips a lane draws as one cluster: each group of `points`
/// (their lefts, in timeline order, on a lane `width` wide) whose pills
/// cannot each be drawn at their own time, a pill starting where its point
/// is. A point joins the group before it while it starts under that
/// group's pill: a lone pill's glyph ([`CHIP_ICON_ONLY`]) or a cluster's,
/// `cluster` points wide ([`cluster_width`]). Points at one time always
/// group. Near the lane's end a pill is held inside it by what it shows (a
/// lone pill its glyph, a cluster its count), and held back the same way
/// before a range that starts on it, one of `walls` (the lane's ranges'
/// starts), so the range hides none of it (at the lane's start, with no
/// room before the range, the range gives way: [`chip_places`]). A point
/// there counts from where its glyph would be drawn, and a group whose
/// pill is held back over the one before it takes that one in. Each group
/// is its points' indices, a lone point a group of one.
pub fn point_groups(
    points: &[f32],
    walls: &[f32],
    width: f32,
    cluster: impl Fn(usize) -> f32,
) -> Vec<Vec<usize>> {
    let in_view = |left: f32| (0.0..=width).contains(&left);
    // Where a group's pill starts and how far it reaches.
    let pill = |group: &[usize]| -> (f32, f32) {
        let left = points[group[0]];
        let reach = if group.len() == 1 {
            CHIP_ICON_ONLY
        } else {
            cluster(group.len())
        };
        // The first range to start after it (or with it: the lane orders a
        // pill before a range at its time), or the lane's end. A lone pill
        // held back by its glyph alone too: left at its note, the range
        // drawn after it covered all but a sliver of it.
        let end = walls
            .iter()
            .copied()
            .filter(|&w| w >= left)
            .fold(width, f32::min);
        let start = if in_view(left) {
            left.min(end - reach).max(0.0)
        } else {
            left
        };
        (start, reach)
    };
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (i, &left) in points.iter().enumerate() {
        let held = if in_view(left) {
            left.min(width - CHIP_ICON_ONLY).max(0.0)
        } else {
            left
        };
        let joins = groups.last().is_some_and(|group| {
            let (start, reach) = pill(group);
            held < start + reach
        });
        match groups.last_mut() {
            Some(group) if joins => group.push(i),
            _ => groups.push(vec![i]),
        }
    }
    // A pill held back from the lane's end or a range may now start under
    // the pill before it: that group joins it (and the joined one may reach
    // back further still).
    let mut at = groups.len();
    while at >= 2 {
        let (start, _) = pill(&groups[at - 1]);
        let (before, reach) = pill(&groups[at - 2]);
        if start < before + reach {
            let last = groups.remove(at - 1);
            groups[at - 2].extend(last);
        }
        at -= 1;
    }
    groups
}

/// The groups a marker lane draws its pills in: [`point_groups`] of its
/// `points` (their lefts, in timeline order), with what a pill leaves
/// nothing of taken into that pill's group, listed in its cluster: each of
/// `ranges` (`(left, bar width)`, in timeline order) with no room on its
/// bar for its label past the pill, each pill under the labels moved past
/// it ([`chip_places`]), and each range starting under a pill held back
/// over it, before the pill's point. They start under a pill that could
/// not be held back clear of them (at the lane's start), under the labels
/// moved past it, or under a pill held back before the next range (or the
/// lane's end) over their start: drawn, nothing of such a range could be
/// read, and often nothing reached (the pill over its label, the next
/// range over its bar), and such a pill would cover a moved label's glyph.
/// Each groups as a point at the time of the pill's first point, so the
/// pill's count, and its width, take it in. A group's member is a point's
/// index, or a range's past the points' (`points.len() + r`), the pill's
/// point first and a range after the points at its pill's time; a range
/// in no group draws as a range.
pub fn lane_groups(
    points: &[f32],
    ranges: &[(f32, f32)],
    width: f32,
    cluster: impl Fn(usize) -> f32,
) -> Vec<Vec<usize>> {
    // What a chip of the lane is.
    enum Of {
        Range(usize),
        Group(usize),
    }
    let n = points.len();
    // Each member taken into another pill's group: the point it groups at.
    let mut with: Vec<Option<usize>> = vec![None; n + ranges.len()];
    // The point a member groups at, through those it was taken in with.
    fn root_of(with: &[Option<usize>], mut m: usize) -> usize {
        while let Some(w) = with[m] {
            m = w;
        }
        m
    }
    let mut groups = Vec::new();
    // Each round takes a member in at least, or ends: a pill that takes one
    // in only grows, and may leave the next one no room.
    for _ in 0..=with.len() {
        let root = |m: usize| root_of(&with, m);
        let mut members: Vec<(f32, usize)> = (0..n).map(|i| (points[root(i)], i)).collect();
        members.extend(
            (n..with.len())
                .filter(|&m| with[m].is_some())
                .map(|m| (points[root(m)], m)),
        );
        // Stable: a member taken in after the point it groups at.
        members.sort_by(|a, b| a.0.total_cmp(&b.0));
        let lefts: Vec<f32> = members.iter().map(|m| m.0).collect();
        let drawn = |r: usize| with[n + r].is_none();
        let walls: Vec<f32> = (0..ranges.len())
            .filter(|&r| drawn(r))
            .map(|r| ranges[r].0)
            .collect();
        groups = point_groups(&lefts, &walls, width, &cluster)
            .into_iter()
            .map(|group| group.into_iter().map(|i| members[i].1).collect::<Vec<_>>())
            .collect();
        // The lane's chips as it lays them out, as the lane orders them
        // (a pill before a range at its time), each lone pill's label and
        // range's label as wide as its room lets it be: the lane draws it
        // no wider, so what is clear of them here is clear there.
        let mut chips: Vec<(ChipShape, Of)> = Vec::new();
        for (g, group) in groups.iter().enumerate() {
            let whole = group.len() > 1;
            let natural = if whole {
                cluster(group.len())
            } else {
                f32::MAX
            };
            chips.push(((points[group[0]], None, natural, whole), Of::Group(g)));
        }
        for r in (0..ranges.len()).filter(|&r| drawn(r)) {
            let (left, bar) = ranges[r];
            chips.push(((left, Some(bar), f32::MAX, false), Of::Range(r)));
        }
        chips.sort_by(|a, b| a.0 .0.total_cmp(&b.0 .0));
        let laid: Vec<_> = chips.iter().map(|c| c.0).collect();
        let (_, under) = lay_chips(&laid, width);
        let mut taken = false;
        for (chip, pill) in under {
            let Of::Group(g) = chips[pill].1 else {
                continue;
            };
            let at = root_of(&with, groups[g][0]);
            let members = match chips[chip].1 {
                Of::Range(r) => vec![n + r],
                Of::Group(h) => groups[h].clone(),
            };
            for m in members {
                if root_of(&with, m) != at {
                    with[m] = Some(at);
                    taken = true;
                }
            }
        }
        if !taken {
            break;
        }
    }
    groups
}

/// `_MarkerLane`: renders `items` as point pills / range bars over the
/// timeline, with a playhead overlay. Tapping the empty background adds a
/// point at the tapped spot; dragging horizontally adds a marker spanning
/// the drag (with a live selection highlight).
fn marker_lane<'a>(
    header: Element<'a, Message>,
    style: MarkerStyle,
    items: Vec<LaneItem>,
    dur: i64,
    view_start: i64,
    position_ms: i64,
    lane: Lane,
) -> LanePart<'a> {
    let body = responsive(move |size| {
        let w = f64::from(size.width);
        let mut layers: Vec<Element<'a, Message>> = vec![
            well_fill(),
            canvas_widget(MarkerGestures {
                dur,
                view_start,
                lane,
                // The range being drawn is a selection: the accent.
                color: Studio::ACCENT,
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
        ];
        // A marker whose technique was deleted draws faint, its tooltip
        // saying so; any other chip's tooltip is its whole label, shown
        // while the label is cut short ([`MarkerChips`]).
        let styled = |it: &LaneItem| {
            if it.gone.is_some() {
                style.faint()
            } else {
                style
            }
        };
        let tipped = |it: &LaneItem, label: Element<'a, Message>| {
            let (text, tip) = match it.gone {
                Some(gone) => (gone.to_string(), ChipTip::Always),
                None => (it.label.clone(), ChipTip::WhenCut),
            };
            (
                Element::from(material_tooltip(label, text, 6.0).max_width(240.0)),
                tip,
            )
        };
        let mut ranges: Vec<(f32, f32, &LaneItem)> = Vec::new();
        let mut points: Vec<(f32, &LaneItem)> = Vec::new();
        for it in &items {
            match marker_box(it.start_ms, it.end_ms, dur, view_start, w) {
                Some(MarkerBox::Range { left, width }) => {
                    ranges.push((left as f32, width as f32, it));
                }
                Some(MarkerBox::Point { left }) => points.push((left as f32, it)),
                None => {}
            }
        }
        // Each pill at its own time; points too close for that share one
        // cluster pill at the first one's time, which lists them. (Moved
        // back to end at the next one, a crowded pill no longer lined up
        // with its diamond on the clip row.) So does a range a pill leaves
        // no room to reach.
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        let lefts: Vec<f32> = points.iter().map(|(left, _)| *left).collect();
        let bars: Vec<(f32, f32)> = ranges.iter().map(|r| (r.0, r.1)).collect();
        let count_width = |n: usize| cluster_width(n, style.label_font);
        let groups = lane_groups(&lefts, &bars, size.width, count_width);
        let member = |i: usize| match i.checked_sub(points.len()) {
            Some(r) => ranges[r].2,
            None => points[i].1,
        };
        let listed = |r: usize| groups.iter().flatten().any(|&i| i == points.len() + r);
        let mut chips: Vec<Chip<'a>> = Vec::new();
        for group in &groups {
            // A point's: a range is taken in at a point's time, after it.
            let left = points[group[0]].0;
            let first = member(group[0]);
            let whole = group.len() > 1;
            let (label, tip) = if group.len() == 1 {
                tipped(
                    first,
                    marker_chip(styled(first), &first.label, first.reports()),
                )
            } else {
                // Listed in time order: a range is taken in after the
                // points, whatever its time.
                let mut members: Vec<&LaneItem> = group.iter().map(|&i| member(i)).collect();
                members.sort_by_key(|it| it.start_ms);
                let ids = members.iter().map(|it| it.id.clone()).collect();
                (
                    marker_chip(
                        style,
                        &group.len().to_string(),
                        Reports::both(lane.cluster(ids)),
                    ),
                    ChipTip::None,
                )
            };
            chips.push(Chip {
                left,
                whole,
                bar: None,
                label: control(label).named(lane.chip(&first.id)).into(),
                tip,
            });
        }
        // After the pills, so a pill sorts before a range at its time and
        // is held back before it: sorted after, it covered the range's
        // label.
        for (r, &(left, width, it)) in ranges.iter().enumerate() {
            if listed(r) {
                continue;
            }
            let style = styled(it);
            let (label, tip) = tipped(it, range_label(style, &it.label, it.reports()));
            let name = lane.chip(&it.id);
            let bar = control(range_bar(style, it.reports())).named(format!("bar of {name}"));
            chips.push(Chip {
                left,
                whole: false,
                bar: Some((width, bar.into())),
                label: control(label).named(name).into(),
                tip,
            });
        }
        // In timeline order: each label stops at the next marker's start,
        // and a later marker draws over an earlier one's bar.
        chips.sort_by(|a, b| a.left.total_cmp(&b.left));
        // The playhead with them, broken where a chip's label is: drawn
        // over them, it cut a pill's text in two ("Twan|g").
        layers.push(
            MarkerChips::new(chips, CHIP_INSET)
                .playhead(position_ms, dur, view_start)
                .into(),
        );
        Element::from(
            container(iced::widget::Stack::with_children(layers))
                .width(Length::Fill)
                .height(Length::Fill)
                .clip(true),
        )
    });
    LanePart {
        header,
        body: body.into(),
        height: MARKER_LANE_HEIGHT,
    }
}

/// A range's label on its bar: the glyph and the label, on no face of
/// their own, as the bar draws them (the bar's own label is empty); it
/// reports what the bar does. A label of its own, so it can stop at the next
/// marker's start while the bar runs on beneath it.
fn range_label<'a>(style: MarkerStyle, label: &str, reports: Reports) -> Element<'a, Message> {
    let content = row![
        line_icon(style.glyph, 10.0, style.icon_color),
        Space::new().width(5),
        // Clipped to its room: with none, not even the "…" shows.
        container(chip_label(style, label)).clip(true),
    ]
    .align_y(Vertical::Center);
    let face = container(content)
        .padding([0.0, 6.0])
        .height(Length::Fill)
        .align_y(Vertical::Center)
        .clip(true);
    chip_button(face.into(), reports)
}

/// A marker's chip on its lane: at `left`; a range's `bar` (its width and
/// its face, with no label) under its `label`, or a point's pill alone;
/// when its label's tooltip shows. `whole`: a cluster's pill, whose count
/// is never cut.
pub(crate) struct Chip<'a> {
    left: f32,
    whole: bool,
    bar: Option<(f32, Element<'a, Message>)>,
    label: Element<'a, Message>,
    tip: ChipTip,
}

/// When a chip's label, a tooltip, shows its tip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChipTip {
    /// It has none (a cluster's count).
    None,
    /// While the label is cut short: its whole text.
    WhenCut,
    /// Always: a deleted technique's word on it.
    Always,
}

/// A chip's glyph alone, in its 6 px padding: how narrow a chip gets.
pub const CHIP_ICON_ONLY: f32 = 22.0;

/// The narrowest a chip shows its label at, cut short with an ellipsis:
/// the glyph, its gap and a letter or two. Narrower, it shows its glyph
/// alone.
pub const CHIP_MIN_LABELLED: f32 = CHIP_ICON_ONLY + 5.0 + 14.0;

/// Where each of a lane's chips goes: `(left, label width)` for each of
/// `chips` (in timeline order) — `(true left, a range's bar width or None
/// for a point, the label's own width, whether it is a cluster's)` — on a
/// lane `width` wide. A label stops at the next chip's start, ellipsized,
/// its glyph alone where there is no room for a letter (labels drawn over
/// each other read as fragments, "E", "ʋ"); a cluster's count is never cut.
/// A point pill with no room before the lane's end for its glyph (a
/// cluster's: its glyph and count) is held inside it by that, as the note
/// diamonds are, reaching over its notes to the lane's end: one at the
/// lane's end was drawn wholly past it, and could be neither seen nor
/// opened, and a cluster held by its glyph alone read as one note. So is
/// one with a chip after it, which was clipped at the lane's end. A pill
/// is held back the same way before the next chip, a range starting on it
/// (a cluster by its count, a lone pill by its glyph): drawn later, the
/// range's bar and label covered the pill, all but a sliver, and took its
/// press. A range starting under a pill held back so, before its point, is
/// listed in the pill's cluster instead ([`lane_groups`]): its label lay
/// under the pill and its bar under the range after it, so that nothing of
/// it could be read, and often nothing reached. At the lane's start, a
/// range starting closer than that leaves no room for it: the pill stays
/// at the start, over the range's bar, and takes the press before it
/// ([`MarkerChips`]), and the range's label starts past the pill (it
/// covered the count, which opened the range instead), the next such
/// label past that one, but never past its own bar: a range with no room
/// on its bar past them is listed in the pill's cluster instead
/// ([`lane_groups`]), where a label past its bar read as a mark of its
/// own, and ranges whose labels all went to one place under the pill
/// could not be reached at all. Every other pill starts at its
/// note, level with the note's diamond on the clip row; points too close
/// for that were made one cluster before ([`point_groups`]). A range's bar
/// stays where its time is.
pub fn chip_places(chips: &[(f32, Option<f32>, f32, bool)], width: f32) -> Vec<(f32, f32)> {
    lay_chips(chips, width).0
}

/// A chip as [`chip_places`] lays it out: its true left, a range's bar
/// width (None for a point), its label's own width, whether it is a
/// cluster's.
type ChipShape = (f32, Option<f32>, f32, bool);

/// Each chip's `(left, label width)`, as [`chip_places`] gives them.
type ChipPlaces = Vec<(f32, f32)>;

/// [`chip_places`], with the chips it left under a pill: each range whose
/// label has no room on its bar past it, each pill under the labels moved
/// past it, and each range starting under a pill held back over it (before
/// the pill's point), by its index in `chips`, with the index of the pill
/// over it.
fn lay_chips(chips: &[ChipShape], width: f32) -> (ChipPlaces, Vec<(usize, usize)>) {
    let in_view = |left: f32| (0.0..=width).contains(&left);
    let fit = |natural: f32, room: f32| {
        if natural <= room {
            natural
        } else if room >= CHIP_MIN_LABELLED {
            room
        } else {
            CHIP_ICON_ONLY.min(natural)
        }
    };
    let mut out = vec![(0.0, 0.0); chips.len()];
    // Where the chip after each starts (or the lane's end).
    let mut limits = vec![width; chips.len()];
    // Where the next chip in sight starts.
    let mut limit = width;
    for (i, &(left, bar, natural, whole)) in chips.iter().enumerate().rev() {
        limits[i] = limit;
        // What a lone point pill keeps however little room it has.
        let least = CHIP_ICON_ONLY.min(natural);
        let (left, w) = match bar {
            Some(bar) => (left, fit(natural, (limit - left).min(bar))),
            None if !in_view(left) => (left, natural),
            // A cluster's count whole, before the next chip in sight (no
            // later than the lane's end), over its notes.
            None if whole => (left.min(limit - natural).max(0.0), natural),
            // No room for what it keeps before the next chip in sight (or
            // the lane's end): held back by that, over its notes.
            None if limit - left < least => ((limit - least).max(0.0), least),
            // Never before its note: a pill with no room for its label
            // shows its glyph alone where its note is.
            None => (left, fit(natural, limit - left)),
        };
        out[i] = (left, w);
        limit = limit.min(left);
    }
    // A range's label starts past a pill before it that could not be held
    // back clear of it (at the lane's start), and past the labels already
    // moved there, stopping where it did: drawn under the pill, it would
    // show as a fragment past it. Its bar stays at its time, under the
    // pill. A label with no room for its glyph on its bar past them stays
    // where it was, under them: moved, it would end past its bar.
    let mut past = f32::NEG_INFINITY;
    let mut over = 0;
    let mut under = Vec::new();
    for (i, &(left, bar, natural, whole)) in chips.iter().enumerate() {
        let (at, w) = out[i];
        match bar {
            None if whole || in_view(left) => {
                // A pill starting under the labels moved past the one
                // before it, which it would cover.
                if at < past {
                    under.push((i, over));
                } else {
                    over = i;
                    // Held back over the start of a range before its point,
                    // it covers that range's label, and the chips after it
                    // the range's bar: nothing of the range could be read,
                    // and often nothing reached. It goes under the pill,
                    // listed in its cluster, as a range under a pill at the
                    // lane's start is.
                    for j in (0..i).rev().take_while(|&j| chips[j].0 >= at) {
                        if chips[j].1.is_some() && out[j].0 < left {
                            under.push((j, i));
                        }
                    }
                }
                past = past.max(at + w);
            }
            Some(bar) if at < past => {
                if left + bar - past < CHIP_ICON_ONLY {
                    under.push((i, over));
                } else {
                    let room = (limits[i] - past).min(left + bar - past);
                    out[i] = (past, fit(natural, room));
                    past += out[i].1;
                }
            }
            _ => {}
        }
    }
    (out, under)
}

/// A marker lane's chips, laid out together ([`chip_places`]), each wherever
/// it lands, past either edge included (see [`Placed`]), `inset` in from
/// the lane's top and bottom. The pointer reaches them only inside the
/// lane, the topmost first, but the pills (any but a lone one starting
/// before the lane) before every range's label, and the labels before
/// every bar: a pill at the lane's start can have a range's bar start under
/// it, and a label moved past it can lie on the next range's bar
/// ([`chip_places`]), each drawn later, but under the text (iced draws the
/// chips' faces under their labels). Reached in drawing order, a pill
/// there opened the range, and a moved label could not be reached at all.
///
/// A label's tooltip shows as its chip says ([`ChipTip`]): one cut short
/// shows its whole text (one cut to "…", or past the lane's edge, could not
/// be read at all), a deleted technique's always says so. Without the
/// chips' overlays handed on, no tip showed in the lane.
pub(crate) struct MarkerChips<'a> {
    chips: Vec<(f32, Option<f32>, bool, ChipTip)>,
    /// Each chip's elements in drawing order: a range's bar, then its label.
    elements: Vec<Element<'a, Message>>,
    /// `elements`' indices in the order the pointer reaches them, the last
    /// first: the bars, then the ranges' labels, then the pills, each in
    /// drawing order.
    order: Vec<usize>,
    inset: f32,
    /// The playhead drawn over the chips (its time, the timeline's length
    /// and the view's start), broken around their labels.
    playhead: Option<(i64, i64, i64)>,
}

/// Which of a lane's chips' elements show their tooltips, as last laid
/// out.
#[derive(Debug, Default)]
struct ChipTips(Vec<bool>);

impl<'a> MarkerChips<'a> {
    pub(crate) fn new(chips: Vec<Chip<'a>>, inset: f32) -> Self {
        let mut places = Vec::new();
        let mut elements = Vec::new();
        let (mut bars, mut labels, mut pills) = (Vec::new(), Vec::new(), Vec::new());
        for chip in chips {
            let bar = chip.bar.map(|(w, bar)| {
                bars.push(elements.len());
                elements.push(bar);
                w
            });
            // A lone pill before the lane is cut by its edge, its width its
            // label's own: over the lane's first chips, it would take their
            // presses.
            if bar.is_none() && (chip.whole || chip.left >= 0.0) {
                pills.push(elements.len());
            } else {
                labels.push(elements.len());
            }
            elements.push(chip.label);
            places.push((chip.left, bar, chip.whole, chip.tip));
        }
        let mut order = bars;
        order.extend(labels);
        order.extend(pills);
        Self {
            chips: places,
            elements,
            order,
            inset,
            playhead: None,
        }
    }

    /// The lane's playhead at `position_ms` (of a `dur` timeline, the view
    /// from `view_start`), drawn over the chips and broken where it would
    /// cross a label ([`line_runs`]): a pill's face, a range's glyph and
    /// text. It crosses a range's bar elsewhere.
    pub(crate) fn playhead(mut self, position_ms: i64, dur: i64, view_start: i64) -> Self {
        self.playhead = Some((position_ms, dur, view_start));
        self
    }
}

/// How far the lane's playhead stops above and below a chip's label.
const CHIP_CLEARANCE: f32 = 1.0;

impl Widget<Message, Theme, Renderer> for MarkerChips<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<ChipTips>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(ChipTips::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.elements.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.elements);
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let size = limits.resolve(Length::Fill, Length::Fill, Size::ZERO);
        let height = (size.height - 2.0 * self.inset).max(0.0);
        let exactly = |w: f32| {
            let w = w.max(0.0);
            layout::Limits::new(Size::new(w, height), Size::new(w, height))
        };
        // Each label at its own width first.
        let loose = layout::Limits::new(Size::new(0.0, height), Size::new(f32::INFINITY, height));
        let mut at = 0;
        let mut measured = Vec::with_capacity(self.chips.len());
        for &(left, bar, whole, _) in &self.chips {
            if bar.is_some() {
                at += 1;
            }
            let natural = self.elements[at]
                .as_widget_mut()
                .layout(&mut tree.children[at], renderer, &loose)
                .size()
                .width;
            measured.push((left, bar, natural, whole));
            at += 1;
        }
        let places = chip_places(&measured, size.width);
        let mut nodes = Vec::with_capacity(self.elements.len());
        let mut tips = Vec::with_capacity(self.elements.len());
        let mut at = 0;
        for ((&(left, bar, _, tip), &(label_left, label_w)), &(_, _, natural, _)) in
            self.chips.iter().zip(&places).zip(&measured)
        {
            if let Some(bar_w) = bar {
                nodes.push(
                    self.elements[at]
                        .as_widget_mut()
                        .layout(&mut tree.children[at], renderer, &exactly(bar_w))
                        .move_to(Point::new(left, self.inset)),
                );
                tips.push(false);
                at += 1;
            }
            let node = self.elements[at]
                .as_widget_mut()
                .layout(&mut tree.children[at], renderer, &exactly(label_w))
                .move_to(Point::new(label_left, self.inset));
            // Cut short: narrower than its text, past an edge, or its text
            // cut inside its own room (a pill's label stops at 150 px, so
            // its natural width is never more: a long name was cut there
            // with no tip, and two that start alike read the same).
            let mut cut = || {
                label_w + 0.5 < natural
                    || label_left < -0.5
                    || label_left + label_w > size.width + 0.5
                    || studio_text::is_cut(
                        &mut self.elements[at],
                        &mut tree.children[at],
                        Layout::new(&node),
                        renderer,
                    )
            };
            tips.push(match tip {
                ChipTip::None => false,
                ChipTip::WhenCut => cut(),
                ChipTip::Always => true,
            });
            nodes.push(node);
            at += 1;
        }
        tree.state.downcast_mut::<ChipTips>().0 = tips;
        layout::Node::with_children(size, nodes)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let Tree {
            state, children, ..
        } = tree;
        let tips = &state.downcast_ref::<ChipTips>().0;
        let overlays: Vec<_> = self
            .elements
            .iter_mut()
            .zip(children.iter_mut())
            .zip(layout.children())
            .enumerate()
            .filter(|(i, _)| tips.get(*i) == Some(&true))
            .filter_map(|(_, ((element, tree), child))| {
                element
                    .as_widget_mut()
                    .overlay(tree, child, renderer, viewport, translation)
            })
            .collect();
        (!overlays.is_empty()).then(|| overlay::Group::with_children(overlays).overlay())
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let cursor = Placed::cursor(cursor, layout.bounds());
        for ((element, tree), child) in self
            .elements
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
        {
            element
                .as_widget()
                .draw(tree, renderer, theme, style, child, cursor, viewport);
        }
        let bounds = layout.bounds();
        let Some((position_ms, dur, view_start)) = self.playhead else {
            return;
        };
        let Some(x) = playhead_x(position_ms, view_start, dur, f64::from(bounds.width)) else {
            return;
        };
        let x = crisp(x as f32);
        // The labels' boxes, in the lane: each chip's last element.
        let mut children = layout.children();
        let labels: Vec<Rectangle> = self
            .chips
            .iter()
            .filter_map(|&(_, bar, _, _)| {
                if bar.is_some() {
                    children.next();
                }
                children.next().map(|label| {
                    let b = label.bounds();
                    Rectangle::new(b.position() - (bounds.position() - Point::ORIGIN), b.size())
                })
            })
            .collect();
        for (top, bottom) in line_runs(x, bounds.height, &labels, CHIP_CLEARANCE) {
            renderer::Renderer::fill_quad(
                renderer,
                renderer::Quad {
                    bounds: Rectangle::new(
                        Point::new(bounds.x + x - 0.5, bounds.y + top),
                        Size::new(1.0, bottom - top),
                    ),
                    ..renderer::Quad::default()
                },
                Studio::PLAYHEAD,
            );
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        for ((element, tree), child) in self
            .elements
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            element
                .as_widget_mut()
                .operate(tree, child, renderer, operation);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let cursor = Placed::cursor(cursor, layout.bounds());
        // The topmost first: a chip drawn over another takes the press (a
        // pill before a range's label, a label before a bar: see the
        // type's docs).
        let children: Vec<Layout<'_>> = layout.children().collect();
        for &i in self.order.iter().rev() {
            self.elements[i].as_widget_mut().update(
                &mut tree.children[i],
                event,
                children[i],
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
            if shell.is_event_captured() {
                return;
            }
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let cursor = Placed::cursor(cursor, layout.bounds());
        let children: Vec<Layout<'_>> = layout.children().collect();
        self.order
            .iter()
            .rev()
            .map(|&i| {
                self.elements[i].as_widget().mouse_interaction(
                    &tree.children[i],
                    children[i],
                    cursor,
                    viewport,
                    renderer,
                )
            })
            .find(|i| *i != mouse::Interaction::None)
            .unwrap_or(mouse::Interaction::None)
    }
}

impl<'a> From<MarkerChips<'a>> for Element<'a, Message> {
    fn from(chips: MarkerChips<'a>) -> Self {
        Element::new(chips)
    }
}

/// `_MarkerChip`: a content-sized point pill (its label bounded, so a long
/// one ellipsizes, and cut shorter still where [`chip_places`] says).
fn marker_chip<'a>(style: MarkerStyle, label: &str, reports: Reports) -> Element<'a, Message> {
    let content = row![
        line_icon(style.glyph, 10.0, style.icon_color),
        Space::new().width(5),
        // Clipped to its room: with none, not even the "…" shows.
        container(chip_label(style, label))
            .max_width(150)
            .clip(true),
    ]
    .align_y(Vertical::Center);
    let face = container(content)
        // 6 to the sides, inside the 1 px outline.
        .padding([0.0, 6.0])
        .height(Length::Fill)
        .align_y(Vertical::Center)
        .clip(true)
        .style(move |_| boxed(Some(style.fill), 4.0, Some(style.border)));
    chip_button(face.into(), reports)
}

/// A chip's label: one line, ellipsized where it is too long, in the
/// middle for a name ([`MarkerStyle::names`]).
fn chip_label<'a>(style: MarkerStyle, label: &str) -> studio_text::StudioText<'a> {
    let text = studio_text(label.to_string())
        .size(type_scale::LABEL)
        .line_height(iced::Pixels(type_scale::LINE))
        .font(style.label_font)
        .color(style.label_color);
    if style.names {
        text.ellipsis_middle()
    } else {
        text.ellipsis(1)
    }
}

/// `_MarkerChip` as a range's bar: the chip's face stretched to its placed
/// width, the span; its glyph and label are [`range_label`]'s, on top.
fn range_bar<'a>(style: MarkerStyle, reports: Reports) -> Element<'a, Message> {
    let face = container(Space::new())
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| boxed(Some(style.fill), 4.0, Some(style.border)));
    chip_button(face.into(), reports)
}

/// What a chip reports: a click, and a right-click (a Control-click comes
/// as one). A right-click opens a menu wherever there is one, at the
/// pointer: a note's, which a click opens in the editor, a marker's or a
/// cluster's list, which a click opens too.
#[derive(Debug, Clone)]
struct Reports {
    click: Message,
    right_click: Message,
}

impl Reports {
    /// `message` for either.
    fn both(message: Message) -> Self {
        Reports {
            click: message.clone(),
            right_click: message,
        }
    }
}

/// A chip's face as a button that [`Reports`], drawing nothing of its own.
fn chip_button<'a>(face: Element<'a, Message>, reports: Reports) -> Element<'a, Message> {
    let button = button(face)
        .padding(0)
        .height(Length::Fill)
        .style(|_: &Theme, _| button::Style {
            background: None,
            text_color: Studio::TEXT_PRIMARY,
            border: Border::default(),
            shadow: Shadow::default(),
            snap: false,
        })
        .on_press(reports.click);
    mouse_area(button)
        .on_right_press(reports.right_click)
        .into()
}

/// The background gesture of a marker lane (`GestureDetector(onTapUp,
/// onHorizontalDrag…)`), drawing the live range highlight. The drag is held
/// in TIMES (ms) — the press's taken at the view start of that moment, not
/// from its pixels on release: follow-cursor can page the view while the
/// button is held, and a click then added its note a page late, a drag a
/// range begun where nobody pressed. The other end is the time under the
/// pointer, which the timeline can scroll under it too. Escape lets go of
/// it all, adding nothing.
struct MarkerGestures {
    dur: i64,
    view_start: i64,
    lane: Lane,
    color: Color,
}

/// A press on the lane's background in progress.
#[derive(Debug, Default)]
pub(crate) struct MarkerDrag {
    /// Where the press landed (lane-local), and the time under it then.
    down: Option<(Point, i64)>,
    /// Moved past the tap slop: no tap on release.
    tap_lost: bool,
    /// The times under the press and the current pointer, once the press
    /// became a horizontal drag.
    range: Option<(i64, i64)>,
}

impl MarkerGestures {
    /// The time under a pointer at `x`, on a lane `width` wide.
    fn ms_at(&self, x: f32, width: f32) -> i64 {
        let w = f64::from(width);
        lane_ms_of(
            clamp_f64(f64::from(x), 0.0, w.max(0.0)),
            self.dur,
            self.view_start,
            w,
        )
    }
}

impl canvas::Program<Message> for MarkerGestures {
    type State = MarkerDrag;

    fn update(
        &self,
        state: &mut MarkerDrag,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        match event {
            // Only the primary button and a mouse: a two-finger trackpad
            // swipe reaches iced as a wheel scroll, and pans the timeline —
            // taken as a range drag it opened the editor for a range nobody
            // drew.
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let at = cursor.position_in(bounds)?;
                // A press whose release never came is let go (Dart's
                // onHorizontalDragCancel), never committed.
                *state = MarkerDrag {
                    down: Some((at, self.ms_at(at.x, bounds.width))),
                    ..MarkerDrag::default()
                };
                Some(canvas::Action::capture())
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let (down, pressed) = state.down?;
                // The pointer is the drag's wherever it goes (over a marker
                // too, which takes no drag).
                let at = pointer(cursor)? - (bounds.position() - Point::ORIGIN);
                if let Some((start, _)) = state.range {
                    state.range = Some((start, self.ms_at(at.x, bounds.width)));
                    return Some(canvas::Action::request_redraw().and_capture());
                }
                if at.distance(down) > TAP_SLOP {
                    state.tap_lost = true;
                }
                if (at.x - down.x).abs() > DRAG_SLOP {
                    // From where it was pressed, not from where the first
                    // move took it (`DragStartBehavior.start`): a quick
                    // drag's first move is some pixels long, and the range
                    // began that much late.
                    state.range = Some((pressed, self.ms_at(at.x, bounds.width)));
                    state.tap_lost = true;
                    return Some(canvas::Action::request_redraw().and_capture());
                }
                None
            }
            // The timeline may have scrolled under a still pointer since the
            // last frame: the range's end is what lies under it now, drawn
            // in this frame. It followed at the next move only.
            canvas::Event::Window(iced::window::Event::RedrawRequested(_)) => {
                let (start, _) = state.range?;
                let at = pointer(cursor)? - (bounds.position() - Point::ORIGIN);
                state.range = Some((start, self.ms_at(at.x, bounds.width)));
                None
            }
            canvas::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                ..
            }) => {
                state.down?;
                *state = MarkerDrag::default();
                Some(canvas::Action::request_redraw().and_capture())
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let (_, pressed) = state.down.take()?;
                let range = state.range.take();
                let tap_lost = std::mem::take(&mut state.tap_lost);
                if let Some((start, cur)) = range {
                    let (s, e) = ordered_range(start, cur);
                    return Some(canvas::Action::publish(self.lane.add(s, Some(e))).and_capture());
                }
                if tap_lost {
                    return Some(canvas::Action::capture());
                }
                Some(canvas::Action::publish(self.lane.add(pressed, None)).and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &MarkerDrag,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let Some((start, cur)) = state.range else {
            return Vec::new();
        };
        let mut frame = Frame::new(renderer, bounds.size());
        let (left, width) = drag_highlight(
            ordered_range(start, cur),
            self.dur,
            self.view_start,
            f64::from(bounds.width),
        );
        let (left, width) = (left as f32, width as f32);
        frame.fill_rectangle(
            Point::new(left, 0.0),
            Size::new(width, bounds.height),
            alpha(self.color, 0.16),
        );
        // `Border.all`: a 1 px line along the inside of the box.
        frame.stroke_rectangle(
            Point::new(left + 0.5, 0.5),
            Size::new((width - 1.0).max(0.0), (bounds.height - 1.0).max(0.0)),
            Stroke::default()
                .with_color(alpha(self.color, 0.5))
                .with_width(1.0),
        );
        vec![frame.into_geometry()]
    }
}

// ------------------------------------------------------------ placement

/// `Positioned(left, top, bottom, width?)` in a clipping `Stack`: lays its
/// child out `top`..`bottom` inset vertically, `width` wide (or at its own
/// width), at `left` — wherever that lands, past either edge included — and
/// fills its parent itself. The pointer reaches the child only inside the
/// parent's box (Flutter hit-tested a stack's children only within it).
pub(crate) struct Placed<'a> {
    content: Element<'a, Message>,
    left: f32,
    top: f32,
    bottom: f32,
    width: Option<f32>,
}

impl<'a> Placed<'a> {
    pub(crate) fn new(
        content: impl Into<Element<'a, Message>>,
        left: f32,
        top: f32,
        bottom: f32,
    ) -> Self {
        Self {
            content: content.into(),
            left,
            top,
            bottom,
            width: None,
        }
    }

    pub(crate) fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// The cursor the child sees: none outside the parent's box.
    fn cursor(cursor: mouse::Cursor, bounds: Rectangle) -> mouse::Cursor {
        if cursor.is_over(bounds) {
            cursor
        } else {
            cursor.levitate()
        }
    }
}

impl Widget<Message, Theme, Renderer> for Placed<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let size = limits.resolve(Length::Fill, Length::Fill, Size::ZERO);
        let height = (size.height - self.top - self.bottom).max(0.0);
        let child_limits = match self.width {
            Some(w) => {
                let w = w.max(0.0);
                layout::Limits::new(Size::new(w, height), Size::new(w, height))
            }
            None => layout::Limits::new(Size::new(0.0, height), Size::new(f32::INFINITY, height)),
        };
        let node = self
            .content
            .as_widget_mut()
            .layout(tree, renderer, &child_limits)
            .move_to(Point::new(self.left, self.top));
        layout::Node::with_children(size, vec![node])
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let Some(child) = layout.children().next() else {
            return;
        };
        self.content.as_widget().draw(
            tree,
            renderer,
            theme,
            style,
            child,
            Self::cursor(cursor, layout.bounds()),
            viewport,
        );
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if let Some(child) = layout.children().next() {
            self.content
                .as_widget_mut()
                .operate(tree, child, renderer, operation);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let Some(child) = layout.children().next() else {
            return;
        };
        self.content.as_widget_mut().update(
            tree,
            event,
            child,
            Self::cursor(cursor, layout.bounds()),
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let Some(child) = layout.children().next() else {
            return mouse::Interaction::None;
        };
        self.content.as_widget().mouse_interaction(
            tree,
            child,
            Self::cursor(cursor, layout.bounds()),
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let child = layout.children().next()?;
        self.content
            .as_widget_mut()
            .overlay(tree, child, renderer, viewport, translation)
    }
}

impl<'a> From<Placed<'a>> for Element<'a, Message> {
    fn from(placed: Placed<'a>) -> Self {
        Element::new(placed)
    }
}
