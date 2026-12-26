//! Port of `ui/song_practice_detail/widgets/track_row.dart`: a
//! Logic/Cubase-style track row — a fixed-width left control header (color
//! bar, name, mute/solo, volume fader, add-note / add-technique and a ⋯
//! menu) followed by the timeline lane with its clips, their waveforms, the
//! live take while recording, the lane's notes and the playhead. A clip can
//! be dragged horizontally to move it in time; a vocal lane can be
//! long-pressed and dragged onto another to reorder. Right-click anywhere
//! opens a context menu.
//!
//! It is drawn as `rust/DESIGN.md`'s track header and clips: a 212 px
//! header with a 3 px stripe in the track's colour ([`take_color`]), the
//! name as typed (12 px medium), M / S, the 8 px-knob volume slider and
//! 24 px icon buttons (`PANEL_SELECTED` when selected); each clip filled
//! with the colour at 10 % (16 % selected), outlined at 32 %
//! (`CLIP_SELECTED_OUTLINE` selected), a 13 px header band holding the
//! name, and its waveform as a filled peak envelope (a muted take's clips at
//! 60 %); notes as small diamonds along the clip's bottom.
//!
//! The row takes plain data (the take, the viewport, what is selected) and
//! reports [`Message`]s; the screen holds what the row cannot: which menu is
//! open (it wraps the row in `track_context_menu::menu_host`, which opens
//! the menu at the press that asked for it), and which lane a reorder drag
//! carries ([`TrackRow::lane_drag`], [`TrackRow::dropping`]).
//!
//! # The gestures
//!
//! Flutter's gesture arena settled which recognizer took a pointer; the
//! row's input handlers reproduce the outcomes a mouse got:
//!
//! - A clip's move-drag starts once the pointer has moved some pixels
//!   horizontally ([`DRAG_SLOP`]); it selects the clip
//!   ([`Message::SelectClip`]), and the clip then keeps the pointer where it
//!   was pressed on it, from the first move and as the timeline scrolls
//!   under it: each reports the clip's new start
//!   ([`Message::ClipMoveLive`]), and the release commits
//!   ([`Message::MoveCommit`]). (Dart swallowed the movement that won the
//!   drag, `DragStartBehavior.start`: a quick drag's first is most of it.)
//!   Escape puts the clip back where it was, and commits that.
//!   A press that does not drag is a tap (released
//!   within the 18 px tap slop): it selects the clip, opens the note, or
//!   selects the lane. Only the primary button: a two-finger trackpad swipe
//!   reaches iced as a wheel scroll, and pans the timeline, never a clip.
//! - The drag lives in the lane's state, keyed by the clip's id, not in the
//!   clip's widget: Dart had to keep the dragged clip mounted as a 1 px
//!   sliver outside the lane (culling it tore down its recognizer, and the
//!   commit never fired; a keyless cull could transplant the drag onto the
//!   next clip). Here a clip that leaves the viewport mid-drag keeps moving
//!   and commits, whatever is drawn. A drag whose release never came (the
//!   next press arrives first) commits then: a cancelled drag has already
//!   moved the model, so skipping the commit would leave persistence and the
//!   engine silently diverged from what is on screen.
//! - A reorderable lane becomes a reorder drag after a 500 ms press held
//!   within a pixel (`LongPressDraggable` for a mouse): it reports
//!   [`Message::LaneDragStart`], the row fades to 35 % and a label follows
//!   the pointer until the release ([`Message::LaneDragEnd`]). The long
//!   press beats the row's own taps; a control that takes its pointer on
//!   contact (the fader, the buttons, a clip: Dart's long press beat a clip
//!   drag not yet started, so a press held still to aim, then dragged,
//!   reordered the take) beats it. While the screen says another lane is
//!   being dragged, a reorderable row reports the pointer entering and
//!   leaving it ([`Message::LaneDragOver`]: the screen sets
//!   [`TrackRow::dropping`], the 2 px drop line) and a release over it
//!   ([`Message::CrossLaneMove`]). The whole row — an expanded take's
//!   sub-lanes too — is the drop target; only the main row drags and
//!   highlights.
//!
//! iced lists are not lazy: a row scrolled out of the lane list mid-drag is
//! still in the tree, and the release reaches it wherever the pointer is
//! (Dart committed from `dispose`). A row the screen stops showing mid-drag
//! owes its commit to the screen.
//!
//! # Repaints
//!
//! Dart kept the header and the body as subtrees of their own
//! (`StableSubtree` + `RepaintBoundary`) so a fader tick or a pan repainted
//! only what changed. iced rebuilds the view; what is costly is the
//! waveforms, and each clip's canvas keeps a cache keyed by its peaks (by
//! identity: [`clip_peaks`] hands out one shared buffer per clip for as long
//! as its peaks are the same), its slice and its color, so a fader, pan-knob
//! or FX tick on the lane leaves every clip's waveform cached, and a pan
//! redraws them.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use crate::ui::core::text;
use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{overlay, renderer, Clipboard, Shell, Widget};
use iced::alignment::Vertical;
use iced::keyboard::key::Named;
use iced::widget::text::Wrapping;
use iced::widget::{
    canvas as canvas_widget, center, column, container, mouse_area, pin, responsive, row, stack,
    Space,
};
use iced::{
    keyboard, mouse, touch, widget, window, Border, Color, Element, Event, Length, Padding, Point,
    Rectangle, Renderer, Shadow, Size, Theme, Vector,
};
use vocara_model::models::audio_track::{AudioClip, AudioTrack};
use vocara_model::models::fx_bus::{FxBus, BUS_COLOR};
use vocara_model::util::dart_num::round_to_i64;

use super::analysis_lanes::{hint_playhead, NO_AUDIO_HINT};
use super::track_context_menu::argb;
use crate::ui::core::icons::{self, Icon};
use crate::ui::core::theme::{alpha, boxed, clip, fill, font, radius, type_scale, Studio};
use crate::ui::core::widgets::button::{self, button};
use crate::ui::core::widgets::controls::{icon_button, labelled, msr_button, view_toggle, MsrKind};
use crate::ui::core::widgets::focus_ring::{stop, Stop, DELETE_KEYS};
use crate::ui::core::widgets::focus_traversal::{row_of, timeline_of};
use crate::ui::core::widgets::gesture::{is_double, pointer, tap_time, DRAG_SLOP};
use crate::ui::core::widgets::line_icon::{glyphs, line_icon, line_icon_inherit};
use crate::ui::core::widgets::material_tooltip::{material_tooltip, told_apart_tooltip};
use crate::ui::core::widgets::opacity_layer::{opacity_layer, Effects as _};
use crate::ui::core::widgets::painter::KeyedCache;
use crate::ui::core::widgets::studio_controls::studio_fader;
use crate::ui::core::widgets::studio_text::{line_width, studio_text, ELLIPSIS};
use crate::ui::core::widgets::waveform_painter::{
    visible_peak_slice, LiveWaveformPainter, PeakSlice, PlayheadPainter, TimelineGridPainter,
    WaveformPainter,
};
use crate::ui::core::widgets::wrap::Wrap;

#[cfg(test)]
mod tests;

/// Width of the per-track header column (Logic/Cubase style): name,
/// mute/solo, volume and actions live here; the waveform fills the timeline
/// to its right (`DESIGN.md`: the track header column is 212).
pub const TRACK_HEADER_W: f32 = 212.0;

/// A track row's height, its 1 px bottom line included.
pub const TRACK_ROW_HEIGHT: f32 = 60.0;

/// Horizontal inset applied to the timeline column (ruler + lanes + loop
/// band): none, the header column sits flush with the arrange's left edge
/// and the lanes run to its right edge.
pub const TIMELINE_H_MARGIN: f32 = 0.0;

/// How far a clip sits in from its row's top and bottom.
pub const CLIP_INSET: f32 = 4.0;

/// The header's padding: 8 top and bottom, 10 right, 14 left (the stripe's
/// 3 px included).
const HEADER_PADDING: Padding = Padding {
    top: 8.0,
    right: 10.0,
    bottom: 8.0,
    left: 11.0,
};

/// The stripe in the track's colour down the header's left edge.
pub const STRIPE_W: f32 = 3.0;

/// Live recording peaks arrive one per this many ms (matches the view
/// model).
pub const RECORD_INTERVAL_MS: i64 = 50;

/// `kLongPressTimeout`: how long a still press waits to become a reorder
/// drag.
pub const LONG_PRESS_TIMEOUT: Duration = Duration::from_millis(500);

/// How far a mouse press may drift before its long press is off
/// (`kPrecisePointerHitSlop`).
const LONG_PRESS_SLOP: f32 = 1.0;

/// `kTouchSlop`: how far a tap may travel before it is no tap.
const TAP_SLOP: f32 = 18.0;

// ------------------------------------------------------------- geometry

/// Absolute timeline ms → x in a lane `width` wide showing `dur` ms from
/// `view_start`.
fn x_of(ms: i64, dur: i64, view_start: i64, width: f64) -> f64 {
    if dur <= 0 {
        0.0
    } else {
        (ms - view_start) as f64 / dur as f64 * width
    }
}

/// The time at `x` in a lane `width` wide showing `dur` ms from `view_start`,
/// in ms, past its edges too; `None` on a lane with no timeline or no width.
fn time_at(x: f64, dur: i64, view_start: i64, width: f64) -> Option<f64> {
    (dur > 0 && width > 0.0).then(|| view_start as f64 + x / width * dur as f64)
}

/// The visible box (clamped to the window) of a span on a lane, and the
/// slice of its peaks that shows, so a clip far wider than the view stays
/// bounded and stays aligned.
#[derive(Debug, Clone, PartialEq)]
pub struct VisibleSpan {
    pub left: f64,
    pub width: f64,
    /// The peaks in view and their viewport mapping
    /// ([`visible_peak_slice`]).
    pub slice: PeakSlice,
}

/// `visible()`: the box a span (`span_start_ms` for `span_dur_ms`, with
/// `n_peaks` peaks) takes in a lane `width` wide showing `dur` ms from
/// `view_start`, or `None` when none of it is in view.
pub fn visible_span(
    dur: i64,
    view_start: i64,
    width: f64,
    span_start_ms: i64,
    span_dur_ms: i64,
    n_peaks: usize,
) -> Option<VisibleSpan> {
    // A lane laid out narrower than a pixel shows no clip (and its box clamp
    // below, 1 px up to the lane's width, would throw).
    if dur <= 0 || span_dur_ms <= 0 || width < 1.0 {
        return None;
    }
    let span_end = span_start_ms.wrapping_add(span_dur_ms);
    let view_end = view_start.wrapping_add(dur);
    let vs = span_start_ms.max(view_start);
    let ve = span_end.min(view_end);
    if ve <= vs {
        return None;
    }
    // The cut is at WHOLE peak indices while the box starts at the
    // un-quantized viewport edge, so the slice's first peak belongs up to
    // one peak interval BEFORE the box. The shared slice helper hands the
    // painter the discarded fraction (and the box width in peak units) so
    // every peak draws at its true timeline x — anchored to the ruler, not
    // the box.
    let slice = visible_peak_slice(n_peaks, span_start_ms, span_dur_ms, vs, ve);
    let left = x_of(vs, dur, view_start, width);
    Some(VisibleSpan {
        left,
        width: (x_of(ve, dur, view_start, width) - left).clamp(1.0, width),
        slice,
    })
}

/// `clipBox()`: a clip's box on the lane — [`visible_span`], or, for the
/// clip whose move-drag is in flight when it has left the view, a 1 px
/// sliver parked just outside the lane's edge, where the lane clips it
/// invisible. (Dart kept the dragged clip mounted so its recognizer lived;
/// here the drag lives in the lane, and the sliver draws nothing.)
pub fn clip_box(
    clip: &AudioClip,
    dragging: bool,
    dur: i64,
    view_start: i64,
    width: f64,
) -> Option<VisibleSpan> {
    let v = visible_span(
        dur,
        view_start,
        width,
        clip.start_ms,
        clip.duration_ms,
        clip.waveform_peaks.len(),
    );
    if v.is_some() || !dragging {
        return v;
    }
    Some(VisibleSpan {
        left: if clip.end_ms() <= view_start {
            -1.0
        } else {
            width
        },
        width: 1.0,
        slice: PeakSlice {
            range: 0..0,
            index_offset: 0.0,
            index_span: 1.0,
        },
    })
}

/// The live take's fixed pixels-per-sample: the timeline's px/ms × the
/// record interval, so the painter anchors columns to it and the waveform
/// grows without the drawn part shifting.
pub fn recording_pixels_per_sample(dur: i64, width: f64) -> f64 {
    if dur <= 0 {
        1.0
    } else {
        RECORD_INTERVAL_MS as f64 * width / dur as f64
    }
}

/// The forming take's box: `peaks` recorded from `start_ms`, one per
/// [`RECORD_INTERVAL_MS`].
pub fn recording_span(
    dur: i64,
    view_start: i64,
    width: f64,
    start_ms: i64,
    n_peaks: usize,
) -> Option<VisibleSpan> {
    visible_span(
        dur,
        view_start,
        width,
        start_ms,
        n_peaks as i64 * RECORD_INTERVAL_MS,
        n_peaks,
    )
}

/// Where a clip that started at `base_start_ms` when a move-drag picked it up
/// at `from_ms` of the timeline lands with the pointer at `to_ms`.
pub fn dragged_start_ms(base_start_ms: i64, from_ms: f64, to_ms: f64) -> i64 {
    base_start_ms + round_to_i64(to_ms - from_ms)
}

/// How a clip shows the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipLook {
    Plain,
    /// Its lane is selected and no clip is: its fill and header band light.
    Lit,
    /// The selected clip, the one Delete removes: lit, outlined in
    /// `CLIP_SELECTED_OUTLINE`, its name white.
    Selected,
}

/// How a clip shows: [`ClipLook::Selected`] when it is the lane's selected
/// clip, [`ClipLook::Lit`] when its lane is selected with no clip (every
/// clip on it lights). A lane with no clip selected, as Escape leaves it,
/// outlined every clip as the selected one, while Delete removed none.
pub fn clip_look(lane_selected: bool, selected_clip_id: Option<&str>, clip_id: &str) -> ClipLook {
    match selected_clip_id {
        _ if !lane_selected => ClipLook::Plain,
        None => ClipLook::Lit,
        Some(id) if id == clip_id => ClipLook::Selected,
        Some(_) => ClipLook::Plain,
    }
}

/// A lane's colour (`DESIGN.md`, Track colours) wherever it is drawn: its
/// lane in the arrange, its mixer strip's cap, the inspector's colour square
/// and Home's card. A custom tint if set; the backing's neutral; else the
/// take's own colour, by its id ([`Studio::default_track_color`]). It was
/// the take's place in the list: duplicating, adding, deleting or
/// reordering a take recoloured the takes after it. The colour never
/// changes with selection (Logic style) — selection is shown by the header
/// background and the selected clip's outline only.
pub fn take_color(track: &AudioTrack) -> Color {
    lane_color(&track.id, track.color_value, track.is_backing())
}

/// [`take_color`] of the track `id`, tinted `color_value`, a `backing` or
/// a take (for a view that has the track's row, not the track: Home's card).
pub fn lane_color(id: &str, color_value: Option<i64>, backing: bool) -> Color {
    match color_value {
        Some(value) => argb(value),
        None if backing => Studio::TRACK_BACKING,
        None => Studio::default_track_color(id),
    }
}

/// What a take's colour menu shows for `track`: the colour it rings (ARGB)
/// and its automatic swatch's colour, if it has one
/// (`track_context_menu::TrackMenu`). A take's colour is always one of its
/// own: a new take stores the next of the sequence, and one from before
/// that shows the colour its id derives, which the grid rings; it has no
/// Auto. A backing's automatic colour is its grey, with its tint, if any,
/// ringed.
pub fn colour_menu(track: &AudioTrack) -> (Option<i64>, Option<Color>) {
    use vocara_model::models::audio_track::{default_take_color_index, TAKE_COLORS};
    if track.is_backing() {
        (track.color_value, Some(lane_color(&track.id, None, true)))
    } else {
        let derived = TAKE_COLORS[default_take_color_index(&track.id)];
        (Some(track.color_value.unwrap_or(derived)), None)
    }
}

/// The colour a bus shows with no tint of its own: its colour menu's
/// automatic swatch.
pub fn bus_auto_color(bus: &FxBus) -> Color {
    bus_color(&FxBus {
        color_value: None,
        ..bus.clone()
    })
}

/// A bus's colour wherever it is drawn (its lane, its strip, the
/// inspector): its tint, which a new bus is given from the palette in turn
/// (`SongPractice::next_bus_color_at`), else periwinkle (`DESIGN.md`, track
/// colours).
pub fn bus_color(bus: &FxBus) -> Color {
    argb(bus.color_value.unwrap_or(BUS_COLOR))
}

/// The side of a note's diamond on a clip.
pub const NOTE_DIAMOND: f32 = 5.0;

/// How far a note's diamond reaches either side of its centre: the
/// square's half-diagonal.
const NOTE_REACH: f32 = NOTE_DIAMOND * std::f32::consts::FRAC_1_SQRT_2;

/// Where a note's diamond is centred across a lane `width` wide: at its
/// time, held a diamond's reach inside the lane's ends, so a note at the
/// lane's edge (one at 0:00) shows whole. Centred on the edge, half of it
/// was drawn off the lane, under the playhead. None where the note is out of
/// the view: it has no marker, as a clip out of it has no box, or the
/// keyboard's ring went to it where nothing shows ("Delete this note?" asked
/// ⌫ of one not seen), and stayed as the view went on past it, so that Space
/// opened it rather than pause the song.
fn note_x(position_ms: i64, dur: i64, view_start: i64, width: f64) -> Option<f64> {
    let x = x_of(position_ms, dur, view_start, width);
    let reach = f64::from(NOTE_REACH);
    if !(0.0..=width).contains(&x) {
        return None;
    }
    Some(if width < 2.0 * reach {
        x
    } else {
        x.clamp(reach, width - reach)
    })
}

/// The note marker's box (16 × 16, centred on the note's x and on its
/// diamond, which sits 3 px above the clip's bottom) in a lane `size`.
fn note_box(x: f64, size: Size) -> Rectangle {
    let center_y = size.height - CLIP_INSET - 3.0 - NOTE_DIAMOND / 2.0;
    Rectangle::new(
        Point::new(x as f32 - 8.0, center_y - 8.0),
        Size::new(16.0, 16.0),
    )
}

/// Where a note marker takes a tap: 12 × 12 about its diamond (a target
/// larger than the mark).
fn note_hit_box(x: f64, size: Size) -> Rectangle {
    let b = note_box(x, size);
    Rectangle::new(Point::new(b.x + 2.0, b.y + 2.0), Size::new(12.0, 12.0))
}

/// The widget id of a clip's block on its lane (`ValueKey(clip.id)`).
pub fn clip_widget_id(clip_id: &str) -> widget::Id {
    widget::Id::from(format!("clip:{clip_id}"))
}

/// The widget id of the box a clip's waveform is painted in.
pub fn waveform_widget_id(clip_id: &str) -> widget::Id {
    widget::Id::from(format!("waveform:{clip_id}"))
}

// ------------------------------------------------------------ the peaks

/// How many clips' peaks [`clip_peaks`] remembers before it starts over.
const CLIP_PEAKS_CAP: usize = 1024;

static CLIP_PEAKS: LazyLock<Mutex<HashMap<String, Arc<[f64]>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// `clip`'s peaks as a shared buffer: the same one for as long as the clip
/// (by id) has the same peaks, so its waveform's cache — keyed by the
/// buffer's identity, as Dart compared the lists — survives every rebuild
/// that leaves them alone (a fader tick copies the take and its clips), and
/// a clip whose peaks changed (a re-analysis) gets a new one.
pub fn clip_peaks(clip: &AudioClip) -> Arc<[f64]> {
    let same = |a: &[f64], b: &[f64]| {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
    };
    let mut memo = CLIP_PEAKS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(peaks) = memo.get(&clip.id) {
        if same(peaks, &clip.waveform_peaks) {
            return Arc::clone(peaks);
        }
    }
    if memo.len() >= CLIP_PEAKS_CAP {
        memo.clear();
    }
    let peaks: Arc<[f64]> = clip.waveform_peaks.as_slice().into();
    memo.insert(clip.id.clone(), Arc::clone(&peaks));
    peaks
}

// ------------------------------------------------------------- messages

/// What a track row reports.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// A tap on the header or on the lane's empty stretch: select the lane.
    Select,
    /// A clip (its id) was tapped, or its move-drag began, to select it.
    SelectClip(String),
    /// Every tick of a clip's move-drag: the clip and its new absolute start
    /// (ms).
    ClipMoveLive {
        clip_id: String,
        start_ms: i64,
    },
    /// The move-drag ended: persist the new position.
    MoveCommit,
    /// A right-click on a clip (its id): the clip menu, at the press.
    ClipContextMenu(String),
    /// ⌫ on the clip (its id) with the keyboard's ring: delete it, whichever
    /// is selected, asked first.
    DeleteClip(String),
    /// A right-click on the lane, or the ⋯ button: the lane menu, at the
    /// press.
    ContextMenu,
    /// A double click on the header's name: rename the take, as in a DAW.
    Rename,
    /// A note marker (the note's id) was tapped, to edit it.
    EditNote(String),
    /// A right-click on a note marker (the note's id): its menu.
    NoteContextMenu(String),
    /// ⌫ on the marker of a note (its id): delete it, asked first.
    DeleteNote(String),
    AddNote,
    AddTechnique,
    ToggleMute,
    ToggleSolo,
    /// Every volume-fader tick, with the new 0..1 value.
    Volume(f64),
    /// The volume drag ended: persist it.
    VolumeCommit,
    /// The disclosure chevron: fold the inline analysis lanes in or out.
    ToggleExpand,
    /// A long press made this lane a reorder drag: the screen marks it as
    /// the lane being dragged ([`TrackRow::lane_drag`] on every row).
    LaneDragStart,
    /// The reorder drag ended (released anywhere).
    LaneDragEnd,
    /// While another lane is dragged: whether it is over this one now
    /// ([`TrackRow::dropping`]).
    LaneDragOver(bool),
    /// Another lane (its track id) was dropped onto this one.
    CrossLaneMove(String),
}

// ---------------------------------------------------------------- the row

/// `TrackRow(...)`: build it with [`track_row`], configure it, and convert
/// it into an [`Element`].
pub struct TrackRow<'a, M> {
    track: &'a AudioTrack,
    label: String,
    color: Color,
    timeline_duration_ms: i64,
    view_start_ms: i64,
    position_ms: i64,
    selected: bool,
    armed: bool,
    silenced: bool,
    reorderable: bool,
    selected_clip_id: Option<String>,
    missing_clips: Vec<String>,
    recording: Option<(&'a [f64], i64)>,
    recorded_into: bool,
    can_expand: bool,
    expanded: bool,
    expandable: bool,
    sub_lanes: Option<Element<'a, M>>,
    lane_drag: Option<String>,
    dropping: bool,
    on_message: Rc<dyn Fn(Message) -> M + 'a>,
}

/// The row for `track`, headed `label`, on a lane showing
/// `timeline_duration_ms` of the timeline (the visible span; from 0 until
/// [`TrackRow::view_start_ms`]) with the playhead at `position_ms`; its
/// messages reach the screen through `on_message`. Unselected, not armed,
/// not reorderable, not expandable.
pub fn track_row<'a, M>(
    track: &'a AudioTrack,
    label: impl Into<String>,
    timeline_duration_ms: i64,
    position_ms: i64,
    on_message: impl Fn(Message) -> M + 'a,
) -> TrackRow<'a, M> {
    TrackRow {
        track,
        label: label.into(),
        color: take_color(track),
        timeline_duration_ms,
        view_start_ms: 0,
        position_ms,
        selected: false,
        armed: false,
        silenced: false,
        reorderable: false,
        selected_clip_id: None,
        missing_clips: Vec::new(),
        recording: None,
        recorded_into: false,
        can_expand: false,
        expanded: false,
        expandable: false,
        sub_lanes: None,
        lane_drag: None,
        dropping: false,
        on_message: Rc::new(on_message),
    }
}

impl<'a, M> TrackRow<'a, M> {
    /// The lane's colour ([`take_color`] until set).
    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    /// The absolute time (ms) at the lane's left edge: with the visible
    /// span, the timeline viewport.
    pub fn view_start_ms(mut self, ms: i64) -> Self {
        self.view_start_ms = ms;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Whether this take is the record target (REC punches into it) —
    /// shown as a small red arm dot in the lane header.
    pub fn armed(mut self, armed: bool) -> Self {
        self.armed = armed;
        self
    }

    /// Whether a solo elsewhere silences this lane: its clips draw as a
    /// muted take's (the lane looked as live as the soloed one).
    pub fn silenced(mut self, silenced: bool) -> Self {
        self.silenced = silenced;
        self
    }

    /// Whether this lane can be long-press dragged onto another to reorder
    /// (and accepts another dropped onto it).
    pub fn reorderable(mut self, reorderable: bool) -> Self {
        self.reorderable = reorderable;
        self
    }

    /// The selected clip on this lane (highlighted), if any.
    pub fn selected_clip_id(mut self, id: Option<&str>) -> Self {
        self.selected_clip_id = id.map(str::to_string);
        self
    }

    /// The clips (by id) whose audio file is missing: each says so, where
    /// it looked as one that is heard.
    pub fn missing_clips(mut self, ids: Vec<String>) -> Self {
        self.missing_clips = ids;
        self
    }

    /// While this lane is the armed recording target: its live waveform
    /// peaks (one per [`RECORD_INTERVAL_MS`]) from `start_ms` — drawn as a
    /// forming clip.
    pub fn recording(mut self, peaks: &'a [f64], start_ms: i64) -> Self {
        self.recording = Some((peaks, start_ms));
        self
    }

    /// Whether a take is being recorded into this lane, or is still landing
    /// in it: from Stop until its clip was there, seconds of a long one, an
    /// empty lane said of what was just sung that there is no audio in it.
    pub fn recorded_into(mut self, recorded_into: bool) -> Self {
        self.recorded_into = recorded_into;
        self
    }

    /// The inline analysis lanes (Logic-style fold-out): whether the take
    /// can fold them out (the chevron), whether they are out, and whether
    /// the chevron acts (`onToggleExpand` set).
    pub fn expand(mut self, can_expand: bool, expanded: bool, expandable: bool) -> Self {
        self.can_expand = can_expand;
        self.expanded = expanded;
        self.expandable = expandable;
        self
    }

    /// The built toolbar + lanes rendered below the row when expanded.
    pub fn sub_lanes(mut self, sub_lanes: impl Into<Element<'a, M>>) -> Self {
        self.sub_lanes = Some(sub_lanes.into());
        self
    }

    /// The lane (its track id) a reorder drag carries, if any — the same on
    /// every row.
    pub fn lane_drag(mut self, track_id: Option<&str>) -> Self {
        self.lane_drag = track_id.map(str::to_string);
        self
    }

    /// Whether a dragged lane hovers over this one (the 2 px drop line on
    /// top).
    pub fn dropping(mut self, dropping: bool) -> Self {
        self.dropping = dropping;
        self
    }
}

impl<'a, M: 'a> From<TrackRow<'a, M>> for Element<'a, M> {
    fn from(r: TrackRow<'a, M>) -> Self {
        let main = main_row(&r);
        let main = if r.reorderable {
            Element::new(LaneDrag {
                content: main,
                ghost: drag_ghost(&r.label),
            })
        } else {
            main
        };
        let f = Rc::clone(&r.on_message);
        // The main row plus any expanded sub-lanes. The whole column is the
        // drop target — so an expanded take's tall body still accepts a
        // dropped lane — while only the main row drags/highlights.
        let mut content = column![main.map(move |m| f(m))].width(Length::Fill);
        if r.expanded {
            if let Some(sub_lanes) = r.sub_lanes {
                content = content.push(sub_lanes);
            }
        }
        if !r.reorderable {
            return content.into();
        }
        // A lane never accepts itself.
        let candidate = r.lane_drag.filter(|id| *id != r.track.id);
        drop_target(content.into(), candidate, r.on_message)
    }
}

/// The 60 px main row: the header and the lane, a 1 px `BORDER_SUBTLE`
/// line under them, and the drop line over them while a dragged lane
/// hovers. Selection shows in the header (and the clips), not as a wash.
fn main_row<'a, M>(r: &TrackRow<'a, M>) -> Element<'a, Message> {
    let accent = r.color;
    container(column![
        // Always there (0 px when not dropping), so the row below it keeps
        // its widget state as the line comes and goes.
        container(Space::new())
            .width(Length::Fill)
            .height(if r.dropping { 2 } else { 0 })
            .style(fill(Studio::ACCENT_BRIGHT)),
        row![header(r, accent), body(r, accent)].height(Length::Fill),
        container(Space::new())
            .width(Length::Fill)
            .height(1)
            .style(fill(Studio::BORDER_SUBTLE)),
    ])
    .width(Length::Fill)
    .height(TRACK_ROW_HEIGHT)
    .into()
}

// -------------------------------------------------------------- the header

/// A header's frame (`DESIGN.md`, Track header): [`TRACK_HEADER_W`] wide,
/// `PANEL` (`PANEL_SELECTED` when selected), the 3 px stripe in `accent`
/// down its left edge, `content` padded 8 / 10 / 8 / 14, a 1 px `BORDER`
/// line down its right edge.
pub fn header_frame<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    accent: Color,
    selected: bool,
) -> Element<'a, M> {
    container(row![
        container(Space::new())
            .width(STRIPE_W)
            .height(Length::Fill)
            .style(fill(accent)),
        container(content)
            .padding(HEADER_PADDING)
            .width(Length::Fill)
            .height(Length::Fill),
        container(Space::new())
            .width(1)
            .height(Length::Fill)
            .style(fill(Studio::BORDER)),
    ])
    .width(TRACK_HEADER_W)
    .height(Length::Fill)
    .style(fill(if selected {
        Studio::PANEL_SELECTED
    } else {
        Studio::PANEL
    }))
    .into()
}

/// A header's name: 12 px medium `TEXT_PRIMARY`, as the user typed it,
/// cut in the middle where it is too long and then whole in a tooltip (a
/// take's or a bus's: cut at its end, a bus and its copy read alike). A
/// bus's that another has too says there what tells it from the other
/// (`about`).
pub fn header_name<'a, M: 'a>(name: impl Into<String>, about: Option<&str>) -> Element<'a, M> {
    let name = name.into();
    told_apart_tooltip(
        studio_text(name.clone())
            .size(type_scale::BODY)
            .line_height(iced::Pixels(type_scale::LINE))
            .font(font::MEDIUM)
            .color(Studio::TEXT_PRIMARY)
            .width(Length::Fill)
            .ellipsis_middle(),
        name,
        about,
    )
}

/// `_TrackHeader`: the fixed-width left control column for a track
/// (Logic/Cubase mixer-strip style): the stripe, the chevron, the name and
/// the ⋯ menu; then mute/solo, the volume slider and the add-note /
/// add-technique buttons. A tap on it selects the lane; a right-click opens
/// the lane menu.
fn header<'a, M>(r: &TrackRow<'a, M>, accent: Color) -> Element<'a, Message> {
    let track = r.track;
    let mut top = row![].spacing(6).align_y(Vertical::Center);
    if r.can_expand {
        top = top.push(disclose_button(r.expanded, r.expandable));
    }
    // In a row with the name: a press on the ⋯ arms the take, and the button is
    // the same one with the dot there, so that a key's ring stays on it.
    let mut name = row![].spacing(6).align_y(Vertical::Center);
    if r.armed {
        // A red dot alone did not say what it meant: its tooltip does.
        let dot = container(Space::new().width(7).height(7))
            .style(|_| boxed(Some(Studio::RECORD), 3.5, None));
        name = name.push(labelled(material_tooltip(dot, ARMED, 6.0), ARMED));
    }
    top = top
        .push(name.push(header_name(r.label.clone(), None)))
        .push(track_menu_button(Message::ContextMenu));
    let mut controls = row![
        msr_button(MsrKind::Mute, track.muted, Some(Message::ToggleMute)).size(20.0, 18.0),
        Space::new().width(4),
        msr_button(MsrKind::Solo, track.soloed, Some(Message::ToggleSolo)).size(20.0, 18.0),
        Space::new().width(8),
        container(
            studio_fader(track.volume, Message::Volume, Message::VolumeCommit)
                .keys(HEADER_FADER_KEYS)
        )
        .width(Length::Fill),
    ]
    .align_y(Vertical::Center);
    // Note/technique annotations apply to vocal takes only — the backing
    // track gets no add buttons.
    if !track.is_backing() {
        controls = controls
            .push(Space::new().width(4))
            .push(header_button(glyphs::NOTE, ADD_NOTE, Message::AddNote))
            .push(header_button(
                glyphs::PULSE,
                ADD_TECHNIQUE,
                Message::AddTechnique,
            ));
    }
    let content = column![top, Space::new().height(Length::Fill), controls].width(Length::Fill);
    let area = header_taps(
        content,
        Message::Select,
        Message::Rename,
        Message::ContextMenu,
    );
    header_frame(area, accent, r.selected)
}

/// A lane header's taps over `content` (a take's or a bus's): a tap selects
/// the lane (`on_select`), a double click's second (`gesture::is_double`) on
/// the name's row (the header's top half) renames it (`on_rename`), as in a
/// DAW, and a right-click opens its menu (`on_menu`). The first click of a
/// double click selects; elsewhere on the header a double click is two
/// taps. A press a control in it took (a button, the fader) is no tap. From
/// the keyboard, Space and Return select it, and F2 renames it.
pub fn header_taps<'a, M: Clone + 'a>(
    content: impl Into<Element<'a, M>>,
    on_select: M,
    on_rename: M,
    on_menu: M,
) -> Element<'a, M> {
    let (select, rename) = (on_select.clone(), on_rename.clone());
    let area = mouse_area(Wrap::<M, TapState>::new(
        container(content).width(Length::Fill).height(Length::Fill),
        Box::new(move |state, event, bounds, cursor, shell| match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => {
                if cursor.is_over(bounds) && !shell.is_event_captured() {
                    shell.publish(on_menu.clone());
                }
            }
            _ => {
                if let Some(at) = state.update(event, bounds, cursor, shell.is_event_captured()) {
                    let on_name = at.y < bounds.y + bounds.height / 2.0;
                    let double = state
                        .last_tap
                        .take()
                        .is_some_and(|(p, t)| is_double(p, t, at, tap_time()));
                    if double && on_name {
                        shell.publish(on_rename.clone());
                    } else {
                        state.last_tap = Some((at, tap_time()));
                        shell.publish(on_select.clone());
                    }
                }
            }
        }),
    ))
    .interaction(mouse::Interaction::Pointer);
    let header = stop(area).press(vec![select]).key([Named::F2], rename);
    header_row(header, HEADER_KEYS)
}

/// The Master's header over `content`. A click on it does nothing, nor do Space
/// and Return; the keys come to it after the last bus, and its level lies in it
/// as the others' do in theirs.
pub fn master_header<'a, M: Clone + 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    let area = container(content).width(Length::Fill).height(Length::Fill);
    header_row(stop(area).rests(), MASTER_KEYS)
}

/// `header` as one of [`HEADERS`], which says `keys` while it has the ring.
fn header_row<'a, M: Clone + 'a>(header: Stop<'a, M>, keys: &'static str) -> Element<'a, M> {
    row_of(HEADERS, material_tooltip(header, keys, 6.0).for_ring())
}

/// The headers of the takes, the buses and the Master, as the keys go from one
/// to the next (`focus_traversal::row_of`), and what lies in the takes' lanes.
const HEADERS: &str = "headers";
const LANES: &str = "lanes";

/// What a header says of the keys while it has the ring: Tab goes on past what
/// is in it.
pub const HEADER_KEYS: &str =
    "\u{2190} and \u{2192} go to its buttons, \u{2191} and \u{2193} to other tracks";

/// What the Master's says, which has no buttons, nor other tracks over it in an
/// empty song.
pub const MASTER_KEYS: &str = "\u{2192} goes to its level";

/// How the keys come to set the fader in a header, its tooltip's last line.
pub const HEADER_FADER_KEYS: &str =
    "Tab to the track and \u{2192} to this to use \u{2191} and \u{2193}";

/// The armed take's red dot's tooltip (and label): the selected take is
/// the one Record records into.
pub const ARMED: &str = "Record goes to this take";

/// The add-note button's tooltip (and label).
pub const ADD_NOTE: &str = "Add note at playhead";

/// The add-technique button's tooltip (and label).
pub const ADD_TECHNIQUE: &str = "Add technique at playhead";

/// A header's icon button: a 24 px panel icon button with a 12 px glyph and
/// its tooltip.
fn header_button<'a>(
    glyph: crate::ui::core::widgets::line_icon::Glyph,
    tip: &'static str,
    on_press: Message,
) -> Element<'a, Message> {
    icon_button(glyph, on_press)
        .panel()
        .icon_size(12.0)
        .tooltip(tip)
        .into()
}

/// A tap (`GestureDetector.onTap`) in flight: the primary press, while it
/// has stayed within the tap slop.
#[derive(Debug, Default)]
struct TapState {
    down: Option<Point>,
    /// The last tap: where it went down and when it completed (for a
    /// double click).
    last_tap: Option<(Point, Instant)>,
}

impl TapState {
    /// Follows the primary button; where a tap went down when one
    /// completed. A press a child took (a button, the fader) is not this
    /// tap; a release with no cursor (the reorder drag let the pointer go)
    /// completes nothing.
    fn update(
        &mut self,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
        captured: bool,
    ) -> Option<Point> {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                self.down = cursor.position_over(bounds).filter(|_| !captured);
                None
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let (Some(down), Some(p)) = (self.down, pointer(cursor)) {
                    if down.distance(p) > TAP_SLOP {
                        self.down = None;
                    }
                }
                None
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                self.down.take().filter(|_| cursor.position().is_some())
            }
            _ => None,
        }
    }
}

/// The chevron's label while the lanes are folded in, and out.
pub const SHOW_LANES: &str = "Show analysis lanes";
pub const HIDE_LANES: &str = "Hide analysis lanes";

/// `_DiscloseButton`: the 10 px chevron that folds the inline analysis
/// lanes in or out — right, or down when out. Inert when the row has no
/// toggle (a tap then selects the lane, as Dart's null `onTap` let it).
fn disclose_button<'a>(expanded: bool, expandable: bool) -> Element<'a, Message> {
    let glyph = container(line_icon_inherit(
        if expanded {
            glyphs::CHEVRON_DOWN
        } else {
            glyphs::CHEVRON_RIGHT
        },
        10.0,
    ))
    .center_x(10)
    .center_y(16);
    let target = button(glyph)
        .padding(0)
        .style(|_, status| button::Style {
            background: None,
            text_color: if matches!(status, button::Status::Hovered | button::Status::Pressed) {
                Studio::TEXT_PRIMARY
            } else {
                Studio::TEXT_FAINT
            },
            border: Border::default(),
            shadow: Shadow::default(),
            snap: false,
        })
        .on_press_maybe(expandable.then_some(Message::ToggleExpand));
    let label = if expanded { HIDE_LANES } else { SHOW_LANES };
    // A double click leaves the lanes as its first click did (`view_toggle`).
    labelled(
        material_tooltip(view_toggle(expanded, target), label, 6.0),
        label,
    )
}

/// The ⋯ button's label.
pub const TRACK_MENU: &str = "Track menu";

/// `TrackMenuButton`: the 20 × 18 ⋯ overflow button (a 14 px `TEXT_FAINT`
/// glyph) — opens the track context menu at its own position, on the press
/// (`onTapDown`). Wrap whatever holds it in the menu host: the host keeps
/// that press for the menu.
pub fn track_menu_button<'a, M: Clone + 'a>(on_tap: M) -> Element<'a, M> {
    let glyph = container(line_icon(glyphs::MORE, 14.0, Studio::TEXT_FAINT))
        .center_x(20)
        .center_y(18);
    let pressed = on_tap.clone();
    let target = Wrap::<M, ()>::new(
        glyph,
        Box::new(move |_, event, bounds, cursor, shell| {
            if let Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) = event {
                if cursor.is_over(bounds) && !shell.is_event_captured() {
                    shell.publish(on_tap.clone());
                    shell.capture_event();
                }
            }
        }),
    )
    .interaction(Box::new(|_, bounds, cursor| {
        cursor
            .is_over(bounds)
            .then_some(mouse::Interaction::Pointer)
    }));
    let target = stop(target).press(vec![pressed]);
    labelled(material_tooltip(target, TRACK_MENU, 6.0), TRACK_MENU)
}

// ---------------------------------------------------------------- the lane

/// What the lane's input needs of the take: its clips' spans and its
/// notes' positions, on the viewport.
struct LaneGeometry {
    dur: i64,
    view_start: i64,
    clips: Vec<(String, i64, i64)>,
    notes: Vec<(String, i64)>,
}

/// What a press on the lane landed on.
#[derive(Debug, Clone, PartialEq)]
enum Hit {
    Clip(String),
    Note(String),
    Lane,
}

impl LaneGeometry {
    fn of(track: &AudioTrack, dur: i64, view_start: i64) -> Self {
        Self {
            dur,
            view_start,
            clips: track
                .clips
                .iter()
                .map(|c| (c.id.clone(), c.start_ms, c.duration_ms))
                .collect(),
            notes: track
                .notes
                .iter()
                .map(|n| (n.id.clone(), n.position_ms))
                .collect(),
        }
    }

    /// What is under `at` (lane coordinates) in a lane `size`: a note marker
    /// over a clip, a later clip over an earlier one (the stack's order).
    fn hit(&self, at: Point, size: Size) -> Hit {
        let width = f64::from(size.width);
        for (id, position) in self.notes.iter().rev() {
            let x = note_x(*position, self.dur, self.view_start, width);
            if x.is_some_and(|x| note_hit_box(x, size).contains(at)) {
                return Hit::Note(id.clone());
            }
        }
        for (id, start, duration) in self.clips.iter().rev() {
            if let Some(v) = visible_span(self.dur, self.view_start, width, *start, *duration, 0) {
                let block = Rectangle::new(
                    Point::new(v.left as f32, CLIP_INSET),
                    Size::new(v.width as f32, (size.height - 2.0 * CLIP_INSET).max(0.0)),
                );
                if block.contains(at) {
                    return Hit::Clip(id.clone());
                }
            }
        }
        Hit::Lane
    }

    /// The time at `x` (lane coordinates) in a lane `width` wide.
    fn time_at(&self, x: f32, width: f32) -> Option<f64> {
        time_at(f64::from(x), self.dur, self.view_start, f64::from(width))
    }

    fn clip_start(&self, id: &str) -> Option<i64> {
        self.clips
            .iter()
            .find(|(clip, _, _)| clip == id)
            .map(|(_, start, _)| *start)
    }
}

/// The lane's pointer state: a primary press in flight, and a clip
/// move-drag.
#[derive(Debug, Default)]
struct LaneState {
    press: Option<LanePress>,
    drag: Option<ClipDrag>,
}

#[derive(Debug)]
struct LanePress {
    /// Where it landed, in lane coordinates, and on the timeline.
    at: Point,
    at_ms: Option<f64>,
    target: Hit,
    /// Still a tap: within the tap slop.
    tap: bool,
}

/// A clip's move-drag (`_ClipRegionState`): the clip, its start when the
/// drag began and the time it was pressed at, and the start last reported.
#[derive(Debug)]
struct ClipDrag {
    clip_id: String,
    base_start_ms: i64,
    from_ms: f64,
    start_ms: i64,
}

impl ClipDrag {
    /// Takes the clip to the pointer, at `to_ms` of the timeline.
    fn follow(&mut self, to_ms: f64, shell: &mut Shell<'_, Message>) {
        let start_ms = dragged_start_ms(self.base_start_ms, self.from_ms, to_ms);
        if start_ms != self.start_ms {
            self.start_ms = start_ms;
            shell.publish(Message::ClipMoveLive {
                clip_id: self.clip_id.clone(),
                start_ms,
            });
        }
    }
}

impl LaneState {
    /// Follows the pointer over the lane; what it reports goes to `shell`.
    fn update(
        &mut self,
        g: &LaneGeometry,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
        shell: &mut Shell<'_, Message>,
    ) {
        let local = |p: Point| Point::new(p.x - bounds.x, p.y - bounds.y);
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                // A drag whose release was lost commits once, as Dart's
                // cancel did: its live moves already moved the model.
                if self.drag.take().is_some() {
                    shell.publish(Message::MoveCommit);
                }
                self.press = cursor.position_over(bounds).map(|p| {
                    let at = local(p);
                    LanePress {
                        at,
                        at_ms: g.time_at(at.x, bounds.width),
                        target: g.hit(at, bounds.size()),
                        tap: true,
                    }
                });
                // A clip takes its pointer on contact, as a fader does: the
                // row's long press does not start from it. A press held
                // still for half a second to aim, then dragged, turned the
                // clip's move into a reorder of the whole take.
                if matches!(
                    &self.press,
                    Some(LanePress {
                        target: Hit::Clip(_),
                        ..
                    })
                ) {
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => {
                let Some(p) = cursor.position_over(bounds) else {
                    return;
                };
                match g.hit(local(p), bounds.size()) {
                    Hit::Clip(id) => shell.publish(Message::ClipContextMenu(id)),
                    Hit::Lane => shell.publish(Message::ContextMenu),
                    // As a right-click on its pill in the notes lane does.
                    Hit::Note(id) => shell.publish(Message::NoteContextMenu(id)),
                }
            }
            // The timeline may have scrolled under a pointer that rests.
            Event::Window(window::Event::RedrawRequested(_)) => {
                if let (Some(drag), Some(p)) = (&mut self.drag, pointer(cursor)) {
                    if let Some(to_ms) = g.time_at(local(p).x, bounds.width) {
                        drag.follow(to_ms, shell);
                    }
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let Some(p) = pointer(cursor).map(local) else {
                    return;
                };
                let to_ms = g.time_at(p.x, bounds.width);
                if let Some(drag) = &mut self.drag {
                    if let Some(to_ms) = to_ms {
                        drag.follow(to_ms, shell);
                    }
                    shell.capture_event();
                    return;
                }
                let Some(press) = &mut self.press else {
                    return;
                };
                if let Hit::Clip(id) = &press.target {
                    if (p.x - press.at.x).abs() > DRAG_SLOP {
                        // The drag wins: no tap. The clip goes the whole way
                        // the pointer has gone since the press: swallowed
                        // (`DragStartBehavior.start`), a quick drag's first
                        // movement left the clip that much short. The clip
                        // dragged is the one selected, as in a DAW: the
                        // selection stayed where it was, and Delete then
                        // asked about another clip.
                        if let (Some(base_start_ms), Some(from_ms), Some(to_ms)) =
                            (g.clip_start(id), press.at_ms, to_ms)
                        {
                            shell.publish(Message::SelectClip(id.clone()));
                            let mut drag = ClipDrag {
                                clip_id: id.clone(),
                                base_start_ms,
                                from_ms,
                                start_ms: base_start_ms,
                            };
                            drag.follow(to_ms, shell);
                            self.drag = Some(drag);
                        }
                        self.press = None;
                        shell.capture_event();
                        return;
                    }
                }
                if press.at.distance(p) > TAP_SLOP {
                    press.tap = false;
                }
            }
            // Escape puts a clip held back where it was. (It let go of the
            // selection, the clip still held.)
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                ..
            }) if !shell.is_event_captured() => {
                if let Some(mut drag) = self.drag.take() {
                    drag.follow(drag.from_ms, shell);
                    shell.publish(Message::MoveCommit);
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if self.drag.take().is_some() {
                    shell.publish(Message::MoveCommit);
                    return;
                }
                let Some(press) = self.press.take() else {
                    return;
                };
                // No cursor: the reorder drag let the pointer go.
                if !press.tap || cursor.position().is_none() {
                    return;
                }
                shell.publish(match press.target {
                    Hit::Clip(id) => Message::SelectClip(id),
                    Hit::Note(id) => Message::EditNote(id),
                    Hit::Lane => Message::Select,
                });
            }
            _ => {}
        }
    }
}

/// `_Body`: the timeline lane — the bar lines, each clip as a block, the
/// forming take while recording, the note markers and the playhead — and
/// its input (see the module docs). That of an empty take says so, as its
/// analysis lanes do: it was blank, as a lane whose take is out of view is.
fn body<'a, M>(r: &TrackRow<'a, M>, accent: Color) -> Element<'a, Message> {
    let track = r.track;
    let label = r.label.clone();
    // Silenced by a solo, it is as unheard as a muted take.
    let muted = track.muted || r.silenced;
    let dur = r.timeline_duration_ms; // the visible span
    let view_start = r.view_start_ms;
    let position_ms = r.position_ms;
    let lane_selected = r.selected;
    let selected_clip_id = r.selected_clip_id.clone();
    let missing_clips = r.missing_clips.clone();
    let recording = r.recording;
    let empty = !track.has_clip() && !track.is_backing() && !r.recorded_into;
    let lanes = responsive(move |size| {
        let width = f64::from(size.width);
        let block_height = (size.height - 2.0 * CLIP_INSET).max(0.0);
        let mut layers: Vec<Element<'a, Message>> = vec![
            // The bar lines (bottom of the stack), on the arrange's own
            // background.
            canvas_widget(TimelineGridPainter {
                timeline_duration_ms: dur,
                color: Studio::GRID,
                start_ms: view_start,
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
        ];
        if empty {
            let says = text(NO_AUDIO_HINT)
                .size(type_scale::LABEL)
                .color(Studio::TEXT_FAINT);
            layers.push(center(says).into());
        }
        // Each clip — its own block, by id.
        for clip in &track.clips {
            let Some(v) = clip_box(clip, false, dur, view_start, width) else {
                continue;
            };
            let region = clip_region(
                clip,
                &label,
                &v,
                accent,
                clip_look(lane_selected, selected_clip_id.as_deref(), &clip.id),
                Heard {
                    muted,
                    missing: missing_clips.contains(&clip.id),
                },
                block_height,
            );
            // From the keyboard, as a click on it does.
            let region = stop(region)
                .named(format!("clip {}", clip.id))
                .radius(radius::SMALL)
                .press(vec![Message::SelectClip(clip.id.clone())])
                .key(DELETE_KEYS, Message::DeleteClip(clip.id.clone()));
            layers.push(pin(region).x(v.left as f32).y(CLIP_INSET).into());
        }
        // The selected clip's outline again, over the clips after it: one
        // overlapping it hid all but its own part of the selection.
        let selected = selected_clip_id
            .as_deref()
            .filter(|_| lane_selected)
            .and_then(|id| track.clips.iter().find(|c| c.id == id))
            .and_then(|clip| clip_box(clip, false, dur, view_start, width));
        if let Some(v) = selected {
            let outline = container(border_overlay(Studio::CLIP_SELECTED_OUTLINE))
                .width(v.width as f32)
                .height(block_height);
            layers.push(pin(outline).x(v.left as f32).y(CLIP_INSET).into());
        }
        // The forming clip while this lane is the armed recording target.
        if let Some((peaks, start_ms)) = recording {
            if let Some(v) = recording_span(dur, view_start, width, start_ms, peaks.len()) {
                let painter = LiveWaveformPainter {
                    peaks: peaks.get(v.slice.range.clone()).unwrap_or(&[]).into(),
                    color: Studio::RECORD,
                    pixels_per_sample: recording_pixels_per_sample(dur, width),
                    // Keeps the absolute sample→column mapping glued to the
                    // timeline when the window edge lands mid-peak.
                    sample_offset: v.slice.index_offset,
                };
                layers.push(
                    pin(forming_clip(painter, v.width as f32, block_height))
                        .x(v.left as f32)
                        .y(CLIP_INSET)
                        .into(),
                );
            }
        }
        for note in &track.notes {
            let Some(x) = note_x(note.position_ms, dur, view_start, width) else {
                continue;
            };
            let at = note_box(x, size);
            let marker = stop(note_marker())
                .named(format!("note {}", note.id))
                .press(vec![Message::EditNote(note.id.clone())])
                .key(DELETE_KEYS, Message::DeleteNote(note.id.clone()));
            layers.push(pin(marker).x(at.x).y(at.y).into());
        }
        layers.push(if empty {
            hint_playhead(NO_AUDIO_HINT, position_ms, dur, view_start)
        } else {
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
        });
        stack(layers)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    });
    let geometry = Rc::new(LaneGeometry::of(track, dur, view_start));
    let cursor_geometry = Rc::clone(&geometry);
    let body = Wrap::<Message, LaneState>::new(
        container(lanes)
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true),
        Box::new(move |state, event, bounds, cursor, shell| {
            state.update(&geometry, event, bounds, cursor, shell);
        }),
    )
    .interaction(Box::new(move |_, bounds, cursor| {
        let p = cursor.position_over(bounds)?;
        let at = Point::new(p.x - bounds.x, p.y - bounds.y);
        match cursor_geometry.hit(at, bounds.size()) {
            Hit::Clip(_) => Some(mouse::Interaction::Grab),
            Hit::Note(_) => Some(mouse::Interaction::Pointer),
            Hit::Lane => None,
        }
    }));
    timeline_of(LANES, body)
}

/// A `color` box with the region's 1 px outline overlaid (not inset),
/// radius 4.
fn border_overlay<'a>(color: Color) -> Element<'a, Message> {
    container(Space::new())
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            border: Border {
                color,
                width: 1.0,
                radius: 4.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

/// The region's 13 px header band in `color`, holding `name` (10 px,
/// `name_color`), rounded where the region is. A name longer than its clip
/// is cut in its middle, as the lane's header cuts it: it ended in the
/// middle of a letter. A region too narrow for the ellipsis itself has the
/// band alone: it showed two of its dots.
fn region_header<'a>(
    name: &str,
    width: f32,
    color: Color,
    name_color: Color,
) -> Element<'a, Message> {
    const PAD: f32 = 6.0;
    let named = width - PAD * 2.0 >= line_width(ELLIPSIS, type_scale::AXIS, font::REGULAR);
    container(named.then(|| {
        studio_text(name.to_string())
            .size(type_scale::AXIS)
            .line_height(iced::Pixels(clip::HEADER_HEIGHT))
            .color(name_color)
            .ellipsis_middle()
    }))
    .padding(Padding::from([0.0, PAD]))
    .width(Length::Fill)
    .height(clip::HEADER_HEIGHT)
    .clip(true)
    .style(move |_| container::Style {
        background: Some(color.into()),
        border: Border {
            radius: iced::border::Radius {
                top_left: 4.0,
                top_right: 4.0,
                bottom_right: 0.0,
                bottom_left: 0.0,
            },
            ..Border::default()
        },
        ..container::Style::default()
    })
    .into()
}

/// A clip's name colour in its header band: white selected, else a light
/// neutral.
pub const CLIP_NAME: Color = Color::from_rgb8(0xD4, 0xD4, 0xDC);

/// What a clip says whose audio file is missing: what the analysis tabs
/// say of its take, as short as a clip is.
pub const MISSING_FILE: &str = "Audio file missing";

/// Whether a clip is heard, and why not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Heard {
    /// Its take is muted, or silenced by a solo.
    muted: bool,
    /// Its audio file is missing.
    missing: bool,
}

/// `_Region`: an audio region (`DESIGN.md`, Track colours) — filled with
/// the track's `color` at 10 % (16 % lit), outlined at 32 %
/// (`CLIP_SELECTED_OUTLINE` selected), a 13 px header band at 22 % (34 %
/// lit) with the take's `name`, and the waveform under it (or
/// "Analyzing…" until its peaks are in); a muted take's at 60 %. One whose
/// audio file is missing reads [`MISSING_FILE`] over a trace of its
/// waveform. All of it over the arrange's background, so the clip is opaque.
fn clip_region<'a>(
    clip: &AudioClip,
    name: &str,
    v: &VisibleSpan,
    color: Color,
    look: ClipLook,
    Heard { muted, missing }: Heard,
    height: f32,
) -> Element<'a, Message> {
    let selected = look == ClipLook::Selected;
    let waveform = |opacity: f32| {
        WaveformPainter::sliced(clip_peaks(clip), v.slice.clone(), color)
            .opacity(opacity)
            .into_canvas()
    };
    let inner: Element<'a, Message> = if missing {
        let says = studio_text(MISSING_FILE)
            .size(type_scale::AXIS)
            .color(Studio::TEXT_SECONDARY)
            .ellipsis(1);
        let trace = clip
            .has_waveform()
            .then(|| waveform(clip::WAVEFORM_MISSING));
        let said = container(says).padding([0, 2]);
        stack![Space::new().width(Length::Fill).height(Length::Fill)]
            .push(trace)
            .push(said.center(Length::Fill))
            .into()
    } else if clip.has_waveform() {
        let opacity = if muted {
            clip::WAVEFORM_MUTED
        } else {
            clip::WAVEFORM
        };
        waveform(opacity).into()
    } else {
        center(
            text("Analyzing…")
                .size(type_scale::AXIS)
                .color(Studio::TEXT_FAINT),
        )
        .into()
    };
    let (fill_alpha, header_alpha) = if look != ClipLook::Plain {
        (clip::FILL_SELECTED, clip::HEADER_SELECTED)
    } else {
        (clip::FILL, clip::HEADER)
    };
    let block = container(column![
        region_header(
            name,
            v.width as f32,
            alpha(color, header_alpha),
            if selected { Color::WHITE } else { CLIP_NAME },
        ),
        container(inner)
            .id(waveform_widget_id(&clip.id))
            .padding([1, 0])
            .width(Length::Fill)
            .height(Length::Fill),
    ])
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| boxed(Some(alpha(color, fill_alpha)), 4.0, None))
    .clip(true);
    // The fill and the waveform keep their colour; the outline marks the
    // selection. Overlaid, not inset (as the forming clip): the painter maps
    // the clip's full width, and an inset drew its edges off the ruler and
    // playhead and shifted the waveform a pixel on selection.
    let border = border_overlay(if selected {
        Studio::CLIP_SELECTED_OUTLINE
    } else {
        alpha(color, clip::OUTLINE)
    });
    let region = container(stack![block, border])
        .id(clip_widget_id(&clip.id))
        .width(v.width as f32)
        .height(height);
    let region: Element<'a, Message> = if muted {
        opacity_layer(clip::MUTED_OPACITY, region).into()
    } else {
        region.into()
    };
    // On the arrange's background, opaque: a later clip over an earlier one
    // (the one heard there) hides it, where the two showed through each
    // other as a third clip.
    let region = container(region).style(|_| boxed(Some(Studio::BACKGROUND), 4.0, None));
    if missing {
        // On a clip too short for the words.
        material_tooltip(region, format!("{MISSING_FILE}."), 6.0)
            .when_cut()
            .into()
    } else {
        region.into()
    }
}

/// `_FormingClip`: the clip forming while recording, in `RECORD`. Draws its
/// waveform full-width (border as an overlay, not an inset) at a fixed
/// pixels-per-sample, so the painter width is exactly the clip width and the
/// already-drawn waveform stays pixel-stable as the take grows — the
/// wobble-free way Logic / Pro Tools / Cubase show a live take, rather than
/// a waveform that restretches every frame.
fn forming_clip<'a>(painter: LiveWaveformPainter, width: f32, height: f32) -> Element<'a, Message> {
    let color = Studio::RECORD;
    let block = container(column![
        region_header(
            "Recording",
            width,
            alpha(color, clip::HEADER_SELECTED),
            Color::WHITE
        ),
        // Vertical inset only: horizontal padding would shrink the painter
        // and break the fixed pixels-per-sample mapping.
        container(
            canvas_widget(painter)
                .width(Length::Fill)
                .height(Length::Fill)
        )
        .padding([1, 0])
        .width(Length::Fill)
        .height(Length::Fill),
    ])
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| boxed(Some(alpha(color, clip::FILL_SELECTED)), 4.0, None))
    .clip(true);
    container(stack![block, border_overlay(alpha(color, 0.55))])
        .width(width)
        .height(height)
        .into()
}

/// `_NoteMarker`: a 5 px `TEXT_PRIMARY` diamond centred in a 16 px box (the
/// lane's input opens the note on a tap, as Space and Return do while it has
/// the keyboard's ring).
fn note_marker<'a>() -> Element<'a, Message> {
    canvas_widget(Diamond).width(16).height(16).into()
}

/// A note's diamond: a [`NOTE_DIAMOND`] square turned 45°, radius 1.
struct Diamond;

impl iced::widget::canvas::Program<Message> for Diamond {
    type State = KeyedCache<()>;

    fn draw(
        &self,
        cache: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        vec![cache.draw(renderer, bounds.size(), (), |frame| {
            let c = Point::new(bounds.width / 2.0, bounds.height / 2.0);
            let r = NOTE_REACH;
            let diamond = iced::widget::canvas::Path::new(|b| {
                b.move_to(Point::new(c.x, c.y - r));
                b.line_to(Point::new(c.x + r, c.y));
                b.line_to(Point::new(c.x, c.y + r));
                b.line_to(Point::new(c.x - r, c.y));
                b.close();
            });
            frame.fill(&diamond, Studio::TEXT_PRIMARY);
        })]
    }
}

// ------------------------------------------------------- the reorder drag

/// `_DragGhost`: the floating label shown under the pointer while
/// long-press dragging a lane — a grip glyph and the name (12 px medium, as
/// typed) on a menu-like card with a soft shadow.
fn drag_ghost<'a>(label: &str) -> Element<'a, Message> {
    container(
        row![
            icons::icon(Icon::GripVertical, 13.0, Studio::TEXT_FAINT),
            Space::new().width(6),
            studio_text(label.to_string())
                .size(type_scale::BODY)
                .font(font::MEDIUM)
                .color(Studio::TEXT_PRIMARY)
                .wrapping(Wrapping::None),
        ]
        .align_y(Vertical::Center),
    )
    .padding([6, 10])
    .style(crate::ui::core::theme::menu)
    .into()
}

/// The main row of a reorderable lane, as `LongPressDraggable` made it (see
/// the module docs).
struct LaneDrag<'a> {
    content: Element<'a, Message>,
    ghost: Element<'a, Message>,
}

/// A long press in flight, or the reorder drag it became.
#[derive(Debug, Default)]
struct LaneDragState {
    /// Where the button went down, and when.
    press: Option<(Point, Instant)>,
    /// A frame has found it held long enough. Only the next lifts the lane:
    /// the button may have come up while the app was busy, and that be heard
    /// between the two.
    due: bool,
    /// The long press won: the lane is being dragged.
    dragging: bool,
    /// Where the pointer took the lane, from the row's top-left: where the
    /// ghost appears.
    origin: Vector,
}

impl LaneDragState {
    /// Accepts the long press once the frames show it held long enough. Read
    /// off the clock at any event, a click that a slow frame held apart lifted
    /// its take and did nothing.
    fn check(&mut self, event: &Event, bounds: Rectangle, shell: &mut Shell<'_, Message>) {
        let Some((at, time)) = self.press else {
            return;
        };
        let held = time + LONG_PRESS_TIMEOUT;
        match event {
            Event::Window(window::Event::RedrawRequested(now)) if *now >= held => {}
            _ => {
                shell.request_redraw_at(held);
                return;
            }
        }
        if !std::mem::replace(&mut self.due, true) {
            shell.request_redraw();
            return;
        }
        self.press = None;
        self.dragging = true;
        self.origin = at - bounds.position();
        shell.publish(Message::LaneDragStart);
        shell.invalidate_layout();
        shell.request_redraw();
    }
}

/// A dragged lane's row, as one layer (`childWhenDragging: Opacity(opacity:
/// 0.35)`).
const DRAGGED_OPACITY: f32 = 0.35;

impl Widget<Message, Theme, Renderer> for LaneDrag<'_> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<LaneDragState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(LaneDragState::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content), Tree::new(&self.ghost)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.children.resize_with(2, Tree::empty);
        tree.children[0].diff(&self.content);
        tree.children[1].diff(&self.ghost);
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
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
        let draw = |renderer: &mut Renderer| {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            );
        };
        if tree.state.downcast_ref::<LaneDragState>().dragging {
            renderer.with_opacity_layer(*viewport, DRAGGED_OPACITY, draw);
        } else {
            draw(renderer);
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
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
        let Tree {
            state, children, ..
        } = tree;
        let state = state.downcast_mut::<LaneDragState>();
        if state.dragging {
            match event {
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                | Event::Touch(
                    touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. },
                ) => {
                    // The long press won the pointer: the row's own taps and
                    // drags let it go without acting.
                    self.content.as_widget_mut().update(
                        &mut children[0],
                        event,
                        layout,
                        mouse::Cursor::Unavailable,
                        renderer,
                        clipboard,
                        shell,
                        viewport,
                    );
                    state.dragging = false;
                    shell.publish(Message::LaneDragEnd);
                    shell.invalidate_layout();
                    shell.request_redraw();
                }
                // The ghost follows the pointer.
                Event::Mouse(mouse::Event::CursorMoved { .. }) => shell.request_redraw(),
                _ => {}
            }
            return;
        }
        self.content.as_widget_mut().update(
            &mut children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        let captured = shell.is_event_captured();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                // A control that takes its pointer on contact (the fader, a
                // button) keeps it.
                state.press = cursor
                    .position_over(bounds)
                    .filter(|_| !captured)
                    .map(|p| (p, tap_time()));
                state.due = false;
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some((at, _)) = state.press {
                    // Moved off the spot, or a clip drag took the pointer.
                    let drifted = pointer(cursor).is_none_or(|p| p.distance(at) > LONG_PRESS_SLOP);
                    if captured || drifted {
                        state.press = None;
                    }
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.press = None;
            }
            _ => {}
        }
        state.check(event, bounds, shell);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        if tree.state.downcast_ref::<LaneDragState>().dragging {
            return mouse::Interaction::None;
        }
        self.content.as_widget().mouse_interaction(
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
        let Tree {
            state, children, ..
        } = tree;
        let state = state.downcast_ref::<LaneDragState>();
        let [content_tree, ghost_tree] = children.as_mut_slice() else {
            return None;
        };
        if state.dragging {
            // The feedback's top-left at the pointer
            // (`pointerDragAnchorStrategy`).
            let at = layout.bounds().position() + translation + state.origin;
            return Some(overlay::Element::new(Box::new(Ghost {
                ghost: &mut self.ghost,
                tree: ghost_tree,
                at,
            })));
        }
        self.content
            .as_widget_mut()
            .overlay(content_tree, layout, renderer, viewport, translation)
    }
}

/// The ghost over the window, under the pointer. It takes no input
/// (`IgnorePointer`): the lanes beneath see the pointer, to take the drop.
struct Ghost<'a, 'b> {
    ghost: &'b mut Element<'a, Message>,
    tree: &'b mut Tree,
    /// Where the lane was taken (the press): laid out there, drawn at the
    /// pointer.
    at: Point,
}

impl overlay::Overlay<Message, Theme, Renderer> for Ghost<'_, '_> {
    fn layout(&mut self, renderer: &Renderer, bounds: Size) -> layout::Node {
        self.ghost
            .as_widget_mut()
            .layout(
                self.tree,
                renderer,
                &layout::Limits::new(Size::ZERO, bounds),
            )
            .move_to(self.at)
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        use iced::advanced::Renderer as _;
        // Drawn where the pointer is now, without a relayout per move.
        let offset = cursor
            .position()
            .map_or(Vector::ZERO, |p| p - layout.bounds().position());
        renderer.with_translation(offset, |renderer| {
            self.ghost.as_widget().draw(
                self.tree,
                renderer,
                theme,
                style,
                layout,
                mouse::Cursor::Unavailable,
                &layout.bounds(),
            );
        });
    }

    fn operate(&mut self, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.ghost
            .as_widget_mut()
            .operate(self.tree, layout, renderer, operation);
    }

    fn mouse_interaction(
        &self,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        mouse::Interaction::None
    }
}

/// Whether a dragged lane is over this row (as last reported).
#[derive(Debug, Default)]
struct DropState {
    over: bool,
}

/// `DragTarget`: while `candidate` (another lane) is dragged, reports the
/// pointer entering and leaving `content` and a release over it.
fn drop_target<'a, M: 'a>(
    content: Element<'a, M>,
    candidate: Option<String>,
    on_message: Rc<dyn Fn(Message) -> M + 'a>,
) -> Element<'a, M> {
    Wrap::<M, DropState>::new(
        content,
        Box::new(move |state, event, bounds, cursor, shell| {
            let Some(dragged) = &candidate else {
                state.over = false;
                return;
            };
            match event {
                Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                    let over = cursor.is_over(bounds);
                    if over != state.over {
                        state.over = over;
                        shell.publish(on_message(Message::LaneDragOver(over)));
                    }
                }
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    if cursor.is_over(bounds) {
                        shell.publish(on_message(Message::CrossLaneMove(dragged.clone())));
                    }
                    state.over = false;
                }
                _ => {}
            }
        }),
    )
    .into()
}
