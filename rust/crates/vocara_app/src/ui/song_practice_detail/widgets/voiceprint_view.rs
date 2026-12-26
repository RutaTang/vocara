//! Port of `ui/song_practice_detail/widgets/voiceprint_view.dart`: the
//! bottom dock's voiceprint tabs — Spectrogram, Power, Vowel, Pitch, Timbre,
//! LTAS, Vibrato and Register — each showing the selected take (or the
//! technique screen's clip) or, with the Take/Live toggle on Live, the mic.
//!
//! Every tab reads an [`AnalysisSource`] and nothing else, so the song dock
//! and the technique page show the same views. A tab is a function from the
//! source to an [`Element`] emitting [`Message`]s; the host maps them: a
//! [`Message::Seek`] goes to its playback, a [`Message::SelectLive`] to its
//! live-monitor switch, and a [`Message::ImageRendered`] back to its
//! [`VoiceprintState`].
//!
//! How the Dart structure maps:
//!
//! - The Spectrogram tab's take image: Dart's `SpectrogramImage` widget
//!   rendered and held it in its own state. iced views hold none, so the host
//!   keeps a [`VoiceprintState`] per place it shows the tab, calls
//!   [`VoiceprintState::sync`] after each update while the tab is on screen
//!   and runs the render it returns off the UI thread.
//! - `ValueListenableBuilder<Duration>(vm.position)` /
//!   `ListenableBuilder(monitor)`: an iced view is rebuilt from state on
//!   every message, so each readout reads [`AnalysisSource::position`] or the
//!   monitor when it is built.
//! - `RepaintBoundary` around the still layers (the image, the grid, the
//!   formant overlay, the timbre curves, the register map): each is a canvas
//!   whose cache is keyed by what it shows — the analyses by `Arc` identity,
//!   the spans and ranges by value — never by the playhead, which is its own
//!   canvas on top. A playhead tick or any other notification of the screen
//!   redraws the playhead alone.
//! - The seek `GestureDetector(onTapDown, onHorizontalDragUpdate)`: a canvas
//!   over the take spectrogram that seeks on the press and on every
//!   horizontal move of a drag.
//!
//! Where iced has no widget of Flutter's:
//!
//! - The spectrograms' `ClipRRect(borderRadius: 6)` (the take's and the
//!   live one's wells): iced clips to rectangles, so the panel draws its
//!   four corners outside the rounded rectangle over everything in it, in
//!   the colour its host lays behind it ([`VoiceprintState::with_backdrop`];
//!   the dock's [`BACKDROP`] unless set): what the clip let show of the
//!   backdrop there ([`RoundedCorners`]), the corners' antialiasing the
//!   clip's complement.
//!
//! The look is `DESIGN.md`'s: each tab a sentence-case 11 px header with
//! its legend (small swatches and 11 px text) at the right, readouts of an
//! 11 px label over an 18 px tabular value with its 11 px unit, and its
//! chart in a `WELL` plot well (radius 6, an inset outline); axis labels
//! 10 px tabular in `TEXT_FAINT` / `TEXT_DISABLED`; data in the muted
//! track and status colours, the accent kept for meaning.
//! - The `Tooltip`s are `material_tooltip`'s, fading as Material's did,
//!   below their chip or above it when only there they fit
//!   (`positionDependentBox`), kept 10 px inside the window.

use std::cell::{Ref, RefCell};
use std::f32::consts::FRAC_PI_2;
use std::f64::consts::LN_2;
use std::sync::Arc;
use std::time::Duration;

use crate::ui::core::text;
use iced::alignment::{Horizontal, Vertical};
use iced::border::Radius;
use iced::widget::canvas::{self, Frame, Geometry, LineCap, Path, Stroke};
use iced::widget::text::Alignment;
use iced::widget::{
    canvas as canvas_widget, center, column, container, responsive, row, stack, Row, Space,
};
use iced::{
    mouse, Background, Border, Color, Element, Length, Padding, Pixels, Point, Rectangle, Renderer,
    Shadow, Size, Task, Theme, Vector,
};
use vocara_model::models::audio_track::{AudioClip, AudioTrack};
use vocara_model::models::spectrogram::{AnalysisFraming, Spectrogram, LONGEST_ANALYZED};
use vocara_model::models::voice_metrics::{
    analyze_vibrato_live, note_of, register_score, Ltas, Register, RegisterMap, RegisterOptions,
    Vibrato, VibratoOptions, VoiceMetrics, LIVE_VIBRATO_WINDOW_SEC,
};
use vocara_model::util::dart_num::{clamp_f64, compare_f64, floor_to_i64, round_to_i64};
use vocara_services::monitor_service::{MonitorService, MonitorState};
use vocara_services::spectrogram_service::{NoAnalysis, ANALYZED_RATES};

use super::analysis_lanes::{is_silent, SILENT_HINT};
use super::left_panel::{draw_register_bar, register_color, split_unit};
use super::live_spectrogram::live_spectrogram;
use super::pitch_lane::{
    cents_str, longest_note_vibrato, note_vibrato_of, pitch_lane, pitch_notes_of, pitch_range_of,
    PitchNote,
};
use super::vocal_tract_view::readouts::quoted_vowel;
use crate::ui::core::theme::{self, boxed, fill, font, type_scale, Studio};
use crate::ui::core::widgets::button::{self, button};
use crate::ui::core::widgets::cap_label::cap_label;
use crate::ui::core::widgets::controls::{choice_label, labelled, meter_color};
use crate::ui::core::widgets::fading_scrollbar::{scrollable, Fading};
use crate::ui::core::widgets::gesture::{pointer, DRAG_SLOP};
use crate::ui::core::widgets::keyed::keyed;
use crate::ui::core::widgets::material_tooltip::material_tooltip;
use crate::ui::core::widgets::painter::{
    color_key, curve_step, draw_dots, merged_dots, thinned_line, Dot, KeyedCache, Same,
};
use crate::ui::core::widgets::spectrogram_painter::{
    FormantTrackPainter, FrequencyGridPainter, LiveFormantPainter, PowerSpectrumPainter,
    RenderRequest, Rendered, SpectrogramImage, VowelSpacePainter, F0_COLOR, FORMANT_COLORS,
    SINGERS_FORMANT_BAND, SPECTRUM_ENVELOPE, SPECTRUM_FILL,
};
use crate::ui::core::widgets::studio_controls::minus_sign;
use crate::ui::core::widgets::studio_hint::studio_hint;
use crate::ui::core::widgets::studio_text::{studio_text, tabular_font};
use crate::ui::core::widgets::waveform_painter::PlayheadPainter;
use crate::ui::song_practice_detail::view_model::analysis_source::AnalysisSource;
use crate::util::to_string_as_fixed;

#[cfg(test)]
mod tests;

/// The width of the frequency axis left of the spectra; the tab headers are
/// indented past it.
const AXIS_WIDTH: f32 = 36.0;

// Per-metric colors for the Timbre tab's time curves: the track colours,
// muted and of one lightness.
const TIMBRE_RING: Color = Studio::TRACK_OCHRE;
const TIMBRE_TILT: Color = Studio::TRACK_PERIWINKLE;
const TIMBRE_CPP: Color = Studio::TRACK_SAGE;
const TIMBRE_H1H2: Color = Studio::TRACK_CORAL;

// The least span the Timbre tab's height reads for each curve
// ([`timbre_curve`]), centred on the take's values, so that a change
// smaller than what the metric tells apart reads as small; a take that
// moves further fills the plot. A fixed range per metric would read alike
// across takes, but ring and tilt sit tens of dB apart from voice to voice
// and mic to mic: one range would push some takes against its edge and
// flatten the rest.
/// Ring (singing power ratio, dB): about what lies between a dark tone and
/// a projected one.
const RING_SPAN_DB: f64 = 20.0;
/// Tilt (alpha ratio, dB): about what lies between a soft, breathy tone and
/// a loud, pressed one.
const TILT_SPAN_DB: f64 = 20.0;
/// CPP, on this analysis's scale (dB): a breathy tone reads 0.7, a clean
/// one 2.5 (`vocal_tract::CPP_BREATHY`, `CPP_CLEAN`).
const CPP_SPAN_DB: f64 = 3.0;
/// H1−H2 (dB): the register map's chest-to-head step (`register_score`,
/// centre 3.5 dB, scale 4 dB) from 12% to 88% head.
const H1H2_SPAN_DB: f64 = 16.0;

/// The Ring readout's tooltip, Live and Take. Ring and the Singer's
/// formant ([`SINGERS_FORMANT_TIP`]) both weigh the ring around 3 kHz
/// against the voice's strongest low harmonic. Ring does it moment by
/// moment: each frame's peak at 2–4 kHz over its peak below 2 kHz,
/// averaged over the take's held notes (or the session's). The Singer's
/// formant does it once, on the average spectrum (the take's or the
/// session's): its peak at 2.6–3.8 kHz over its peak from 50 Hz to 2 kHz.
/// The two read different numbers for one take. The tip called Ring the
/// "singer's-formant ring" beside a Summary card named the Singer's
/// formant, as if one measure read two values. Each tip then named its own
/// band and called the other's "the same ring", though the bands differ:
/// each names the other's band now. Both are sentences, and end as the
/// app's sentence tips do, with a full stop.
pub const RING_TIP: &str = "Ring: how strong the voice\u{2019}s ring at 2\u{2013}4 kHz is \
    against its strongest harmonic below 2 kHz, moment by moment; higher carries more. The \
    Singer\u{2019}s formant weighs a narrower band, 2.6\u{2013}3.8 kHz, on the average \
    spectrum instead, so the two read different numbers: compare each with itself.";

/// The Singer's formant readout's tooltip, in the LTAS tab and on the
/// Summary's card (see [`RING_TIP`]).
pub const SINGERS_FORMANT_TIP: &str = "Singer\u{2019}s formant: how strong the ring at \
    2.6\u{2013}3.8 kHz is against the strongest harmonic below 2 kHz, on the average \
    spectrum; higher carries more. Ring, in Timbre, weighs a wider band, 2\u{2013}4 kHz, \
    moment by moment instead, so the two read different numbers: compare each with itself.";

/// The H1−H2 readout's tooltip, Live and Take: a sentence, ending as the
/// app's sentence tips do, with a full stop.
const H1H2_TIP: &str = "First harmonic over the second: higher = lighter, breathier \
    (toward head voice), lower = fuller (chest).";

/// In-tune color for the live tuner (green); off-pitch ramps toward the
/// out-of-tune orange.
const TUNER_GREEN: Color = Studio::IN_TUNE;
const TUNER_OFF: Color = Studio::OUT_OF_TUNE;

/// A chart's data line where it is not a formant or a register: neutral
/// (`DESIGN.md`: the accent is for meaning, not data).
const DATA_LINE: Color = Color::from_rgb8(0xC4, 0xC4, 0xCE);

/// What the dock lays behind the tabs (its content background), which a
/// rounded well's corners show: see [`RoundedCorners`].
pub const BACKDROP: Color = super::bottom_dock::CONTENT_BACKGROUND;

/// The hint of a take-based tab with no take selected: in a new song there
/// is none to select.
pub const SELECT_TAKE_HINT: &str = "Record or select a take to analyze it.";

/// The hint (with a spinner) while the half of the analysis a tab reads is
/// computing.
pub const ANALYZING_HINT: &str = "Analyzing…";

/// What a take-based tab says of a take with audio it has no analysis of:
/// one not recorded as WAV.
pub const NO_ANALYSIS_HINT: &str = "Analysis is available for recorded takes (WAV).";

/// What a tab that shows the mic too adds under a take's empty state.
pub const LIVE_HINT: &str = "Switch to Live to watch your voice as you sing.";

/// What a tab says while a backing is selected: it has no voice analysis
/// (none is made of it); under it, on a tab that shows the mic too
/// (`live`), that the tab does, as of an empty take. The Summary said "Backing
/// track has no voice analysis.", the Vocal tract "No take selected", the
/// others "Select a recorded take to analyze." ([`SELECT_TAKE_HINT`]).
pub fn backing_selected(live: bool) -> String {
    if live {
        format!("{BACKING_HINT}\n{LIVE_HINT}")
    } else {
        BACKING_HINT.to_string()
    }
}

/// What every tab says of a backing ([`backing_selected`]): the
/// accompaniment or the Original.
pub const BACKING_HINT: &str = "This track has no voice analysis.";

/// What stands in for the analysis of a take that has none: what stopped it
/// (its file is missing, it is too long…), or, where its audio is not of a
/// kind that is recorded, that only recorded takes have one, `recorded_only`
/// in the words of the view.
pub fn no_analysis_hint(why: Option<NoAnalysis>, recorded_only: &str) -> String {
    match why {
        Some(NoAnalysis::Missing) => MISSING_AUDIO_HINT.to_string(),
        // One line in the Vocal tract's column, each of them.
        Some(NoAnalysis::TooLong) => {
            let hours = LONGEST_ANALYZED.as_secs() / 3600;
            format!("Takes longer than {hours} hour are not analyzed.")
        }
        Some(NoAnalysis::SampleRate) => {
            let [from, to] = [ANALYZED_RATES.start(), ANALYZED_RATES.end()].map(|hz| hz / 1000);
            format!("Only takes of {from} to {to} kHz are analyzed.")
        }
        Some(NoAnalysis::Unreadable) => UNREADABLE_AUDIO_HINT.to_string(),
        Some(NoAnalysis::Damaged) => DAMAGED_AUDIO_HINT.to_string(),
        Some(NoAnalysis::Failed) => "This take couldn\u{2019}t be analyzed.".to_string(),
        Some(NoAnalysis::Unsupported) | None => recorded_only.to_string(),
    }
}

/// What every view says of a take whose audio file is gone.
pub const MISSING_AUDIO_HINT: &str = "This take\u{2019}s audio file is missing.";

/// What every view says of a take whose audio file can't be read to its end.
pub const UNREADABLE_AUDIO_HINT: &str = "This take\u{2019}s audio file can\u{2019}t be read.";

/// What every view says of a take whose audio file holds no audio any more.
pub const DAMAGED_AUDIO_HINT: &str = "This take\u{2019}s audio file is damaged.";

/// What a take-based tab says of a take it has nothing to show for: no
/// audio in it yet (as its analysis lanes say), or none it could analyze, and
/// `why`;
/// under it, on a tab that shows the mic too (`live`), that it does. Every
/// tab said its own of an empty take: an analysis "available for recorded
/// takes", with the Live hint or without, "Sing a passage…", the Vocal
/// tract "No take selected".
pub fn nothing_to_show(track: &AudioTrack, why: Option<NoAnalysis>, live: bool) -> String {
    let why = if track.has_clip() {
        no_analysis_hint(why, NO_ANALYSIS_HINT)
    } else {
        super::analysis_lanes::NO_AUDIO_HINT.to_string()
    };
    if live {
        format!("{why}\n{LIVE_HINT}")
    } else {
        why
    }
}

/// What a tab says of a take that was analyzed and has nothing sung in it
/// to show. Each said what to sing "to see your dynamics", "to map your
/// range": in front of a recording, an order to sing at it.
pub const NOTHING_SUNG_HINT: &str = "No singing found in this recording.";

/// What every view says of a take with nothing in it to show, whose
/// analysis is `m`: that it is silent, as its Loudness lane does, or that
/// there is no singing in it. Said of a silent take, the second left a
/// singer looking for what was wrong with their singing, not with their
/// microphone.
pub fn nothing_sung_in(m: &Arc<VoiceMetrics>) -> &'static str {
    if is_silent(m) {
        SILENT_HINT
    } else {
        NOTHING_SUNG_HINT
    }
}

/// What every tab about the voice says of a take, whose analysis is `m`, that
/// has none in it anywhere; `None` of one that has.
pub fn no_voice_in(m: &Arc<VoiceMetrics>) -> Option<&'static str> {
    let is_voiceless = m.frames > 0 && !(0..m.frames).any(|fr| m.is_voiced(fr));
    is_voiceless.then(|| nothing_sung_in(m))
}

/// What `said` says of a take ([`nothing_sung_in`]) on a tab that shows the
/// mic too, and that it does.
pub fn or_live(said: &str) -> String {
    format!("{said}\n{LIVE_HINT}")
}

/// What the voiceprint tabs ask their host to do.
#[derive(Debug, Clone)]
pub enum Message {
    /// A tap or a horizontal drag on the take spectrogram: move the shared
    /// playhead here (absolute timeline time; Dart's `vm.seek`).
    Seek(Duration),
    /// The Take/Live toggle: show the live mic (`true`) or the take
    /// (`SourceToggle.onSelect`).
    SelectLive(bool),
    /// The Spectrogram tab's take image finished rendering; hand it to
    /// [`VoiceprintState::rendered`].
    ImageRendered(Rendered),
}

// ------------------------------------------------------------------- state

/// What the voiceprint tabs keep between views: the Spectrogram tab's take
/// image, and the colour its host lays behind the tabs. The host keeps one
/// per place it shows the tab (the dock, the technique page).
pub struct VoiceprintState {
    image: SpectrogramImage,
    /// The spectrogram [`Self::image`] shows, so a view can tell whether it
    /// is the source's.
    shown: Option<Arc<Spectrogram>>,
    /// What shows around the spectrogram wells' rounded corners: the host's
    /// background ([`BACKDROP`], the dock's, unless set).
    backdrop: Color,
}

impl Default for VoiceprintState {
    fn default() -> Self {
        Self {
            image: SpectrogramImage::default(),
            shown: None,
            backdrop: BACKDROP,
        }
    }
}

impl VoiceprintState {
    pub fn new() -> Self {
        Self::default()
    }

    /// A host that lays another colour than the dock's behind the tabs (a
    /// card) says so: the wells' rounded corners show it.
    pub fn with_backdrop(mut self, backdrop: Color) -> Self {
        self.backdrop = backdrop;
        self
    }

    /// Brings the take image up to what the Spectrogram tab shows from `src`.
    /// Call it after every update while the tab is on screen (Dart's
    /// `SpectrogramImage` lived while the tab was built), and run the render
    /// it returns; [`Message::ImageRendered`] brings it back. While the tab
    /// shows no take spectrogram (live, a hint, a spinner) the image is let
    /// go, as Dart's went with its widget.
    pub fn sync(&mut self, src: &dyn AnalysisSource) -> Task<Message> {
        match self.sync_request(src) {
            Some(request) => request.into_task(Message::ImageRendered),
            None => Task::none(),
        }
    }

    /// [`Self::sync`], handing back the render to run instead of a task.
    pub fn sync_request(&mut self, src: &dyn AnalysisSource) -> Option<RenderRequest> {
        let Some(spec) = shown_take_spectrogram(src) else {
            self.clear();
            return None;
        };
        self.shown = Some(Arc::clone(&spec));
        self.image.show(&spec)
    }

    /// Lands a render ([`Message::ImageRendered`]). A render for a take the
    /// tab no longer shows is dropped.
    pub fn rendered(&mut self, done: Rendered) {
        self.image.rendered(done);
    }

    /// Lets go of the take image: the tab left the screen.
    pub fn clear(&mut self) {
        self.image = SpectrogramImage::default();
        self.shown = None;
    }

    /// Whether there is a take image, for tests pinning that a page gone
    /// lets it go.
    #[cfg(test)]
    pub fn holds_an_image(&self) -> bool {
        self.shown.is_some()
    }

    /// Whether the image (rendered or rendering) is `spec`'s.
    fn shows(&self, spec: &Arc<Spectrogram>) -> bool {
        self.shown.as_ref().is_some_and(|s| Arc::ptr_eq(s, spec))
    }
}

/// The spectrogram the Spectrogram tab draws for `src`: the take's, when the
/// tab shows the take (not live, a recorded take selected, its spectrogram
/// computed).
fn shown_take_spectrogram(src: &dyn AnalysisSource) -> Option<Arc<Spectrogram>> {
    if src.live_monitor() || src.spectrogram_loading() {
        return None;
    }
    src.selected_track().filter(|t| !t.is_backing())?;
    src.selected_spectrogram()
}

// ------------------------------------------------------------ time mapping

/// `position.inMilliseconds`.
fn millis(position: Duration) -> i64 {
    i64::try_from(position.as_millis()).unwrap_or(i64::MAX)
}

/// The absolute time a seek at `dx` in a `width`-wide panel lands on. The
/// panel shows the subject in subject-local time [0, dur]; map the click
/// back to the absolute timeline (start + local) so seeking lands on it.
/// (A `Duration` is never negative; a subject starts at or after 0.)
pub fn seek_target(dx: f64, width: f64, duration_ms: i64, start_ms: i64) -> Duration {
    let ms = round_to_i64(start_ms as f64 + clamp_f64(dx / width, 0.0, 1.0) * duration_ms as f64);
    Duration::from_millis(ms.max(0) as u64)
}

/// The absolute playhead `position` as subject-local seconds within the
/// analysis subject's `duration_ms` span (which begins at `start_ms` on the
/// shared timeline), or `None` when the playhead is outside it. Callers pass
/// [`AnalysisSource::analysis_start_ms`] /
/// [`AnalysisSource::analysis_duration_ms`] — the span the shown metrics /
/// spectrogram actually cover: the lane span for a whole-lane subject (a
/// multi-clip aggregate places each clip's frames at its lane-relative
/// offset), or the clip's own span when one clip of a multi-clip lane is
/// selected (its analysis is clip-local).
///
/// `None`, not clamped: a clamped time read the take's first or last frame
/// as if it were under the playhead (a stale edge), so the readouts showed a
/// spectrum, vowel and metrics for audio that is not playing. Outside the
/// span every readout shows its empty state, as the pitch lane does.
pub fn local_seconds(position: Duration, duration_ms: i64, start_ms: i64) -> Option<f64> {
    let ms = millis(position) - start_ms;
    if ms < 0 || ms > duration_ms {
        return None;
    }
    Some(ms as f64 / 1000.0)
}

/// Curve `c`'s value at frame `fr` (NaN past its end: only a malformed
/// analysis gets there).
fn value_at(c: &[f32], fr: usize) -> f64 {
    c.get(fr).map_or(f64::NAN, |&v| f64::from(v))
}

/// The spectrum column and formants the Power tab shows for the take at
/// `position`: an empty column (paints nothing) and no formants outside the
/// subject's span.
pub fn power_readout(
    position: Duration,
    duration_ms: i64,
    start_ms: i64,
    spec: &Spectrogram,
    metrics: Option<&VoiceMetrics>,
) -> (Arc<[f32]>, Vec<f64>) {
    let seconds = local_seconds(position, duration_ms, start_ms);
    // Guard frames > 0: an empty take's f1/f2/f3 are empty lists.
    let fr = match (metrics, seconds) {
        (Some(m), Some(s)) if m.frames > 0 => Some((m, m.frame_at_time(s))),
        _ => None,
    };
    let formants = fr.map_or_else(Vec::new, |(m, fr)| {
        vec![
            value_at(&m.f1, fr),
            value_at(&m.f2, fr),
            value_at(&m.f3, fr),
        ]
    });
    let column: Arc<[f32]> = match seconds {
        None => Arc::from(Vec::new()),
        Some(s) => Arc::from(spec.column_at_time(s)),
    };
    (column, formants)
}

/// The F1 and F2 the Vowel tab marks for the take at `position` (NaN, no
/// dot, outside the subject's span). `m` has frames.
pub fn vowel_formants(
    position: Duration,
    duration_ms: i64,
    start_ms: i64,
    m: &VoiceMetrics,
) -> (f64, f64) {
    match local_seconds(position, duration_ms, start_ms) {
        None => (f64::NAN, f64::NAN),
        Some(s) => {
            let fr = m.frame_at_time(s);
            (value_at(&m.f1, fr), value_at(&m.f2, fr))
        }
    }
}

/// The note under the playhead at `position`.
pub fn playhead_note(
    position: Duration,
    duration_ms: i64,
    start_ms: i64,
    m: &Arc<VoiceMetrics>,
) -> Option<PitchNote> {
    let fr = local_seconds(position, duration_ms, start_ms).map(|s| m.frame_at_time(s))?;
    pitch_notes_of(m)
        .iter()
        .find(|n| fr >= n.start_frame && fr <= n.end_frame)
        .copied()
}

/// The vibrato of the note under the playhead at `position`, memoized per
/// note: a take's vibrato doesn't change as the playhead moves, so it is not
/// recomputed on position ticks.
pub fn playhead_vibrato(
    position: Duration,
    duration_ms: i64,
    start_ms: i64,
    m: &Arc<VoiceMetrics>,
) -> Option<Arc<Vibrato>> {
    playhead_note(position, duration_ms, start_ms, m).map(|n| note_vibrato_of(m, &n))
}

// ------------------------------------------------------------- the guards

/// Hint/loading guard for take-based tabs that need the take's spectrogram.
/// That of a silent take was an empty plot, without a word.
fn with_spectrogram<'a>(
    src: &dyn AnalysisSource,
    build: impl FnOnce(Arc<Spectrogram>, Option<Arc<VoiceMetrics>>) -> Element<'a, Message>,
) -> Element<'a, Message> {
    let track = match src.selected_track() {
        Some(track) if track.is_backing() => return studio_hint(backing_selected(true)).into(),
        Some(track) => track,
        None => return studio_hint(SELECT_TAKE_HINT).into(),
    };
    if src.spectrogram_loading() {
        return studio_hint(ANALYZING_HINT).spinner(true).into();
    }
    let Some(spec) = src.selected_spectrogram() else {
        return studio_hint(nothing_to_show(&track, src.no_analysis(), true)).into();
    };
    match src.selected_metrics() {
        Some(m) if is_silent(&m) => studio_hint(or_live(SILENT_HINT)).into(),
        metrics => build(spec, metrics),
    }
}

/// Hint/loading guard for take-based tabs that need voice metrics.
fn with_metrics<'a>(
    src: &dyn AnalysisSource,
    build: impl FnOnce(Arc<VoiceMetrics>, Arc<AudioTrack>) -> Element<'a, Message>,
) -> Element<'a, Message> {
    let track = match src.selected_track() {
        Some(track) if track.is_backing() => return studio_hint(backing_selected(true)).into(),
        Some(track) => track,
        None => return studio_hint(SELECT_TAKE_HINT).into(),
    };
    if src.metrics_loading() {
        return studio_hint(ANALYZING_HINT).spinner(true).into();
    }
    match src.selected_metrics() {
        // Every tab of a silent take was an empty plot and a row of dashes.
        Some(m) if m.frames > 0 => match no_voice_in(&m) {
            Some(said) => studio_hint(or_live(said)).into(),
            None => build(m, track),
        },
        _ => studio_hint(nothing_to_show(&track, src.no_analysis(), true)).into(),
    }
}

// ------------------------------------------------------------- the tabs

/// `SpectrogramTab`: the 0–5 kHz spectrogram with the F0/formant overlay,
/// from the selected take (seekable, under the playhead) or the live mic.
/// `state` holds the take image (see [`VoiceprintState::sync`]).
pub fn spectrogram_tab<'a>(
    src: &'a dyn AnalysisSource,
    state: &VoiceprintState,
) -> Element<'a, Message> {
    if src.live_monitor() {
        return live_spectrogram_panel(src.monitor(), state.backdrop);
    }
    let backdrop = state.backdrop;
    with_spectrogram(src, |spec, metrics| {
        column![
            tab_header("Spectrogram", Some(formant_legend())),
            axis_row(
                spec.max_hz,
                // The playhead over the well's outline, which lies along the
                // left edge: under it, the line at 0:00 showed as two
                // crumbs in the rounded corners.
                stack![
                    rounded_well(take_spectro_stack(src, state, &spec, metrics), backdrop),
                    playhead(
                        src.position(),
                        src.analysis_duration_ms(),
                        src.analysis_start_ms(),
                        true,
                    ),
                ],
            ),
        ]
        .padding(TAB_PADDING)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    })
}

/// `PowerTab`: the instantaneous power spectrum (take playhead or live).
pub fn power_tab<'a>(src: &'a dyn AnalysisSource) -> Element<'a, Message> {
    if src.live_monitor() {
        let strip = {
            let m = src.monitor().read();
            SpectrumStrip {
                column: m.latest().cloned().unwrap_or_else(|| Arc::from(Vec::new())),
                bin_hz: m.bin_hz(),
                max_hz: m.max_hz(),
                formants: vec![m.current_f1(), m.current_f2(), m.current_f3()],
                min_ceil_db: Some(48.0),
            }
        };
        // Live, as the other tabs mark it, and with a word until the mic
        // has given a spectrum (an empty plot said nothing).
        let trailing = row![live_dot(), spectrum_legend(&strip.formants)]
            .spacing(14)
            .align_y(Vertical::Center);
        let body = if strip.column.is_empty() {
            axis_well_hint(POWER_LIVE_HINT)
        } else {
            spectrum_strip(strip)
        };
        return padded(
            column![tab_header("Power spectrum", Some(trailing.into())), body],
            TAB_PADDING,
        );
    }
    with_spectrogram(src, |spec, metrics| {
        let (column, formants) = power_readout(
            src.position(),
            src.analysis_duration_ms(),
            src.analysis_start_ms(),
            &spec,
            metrics.as_deref(),
        );
        let legend = spectrum_legend(&formants);
        // Past the end of the take, or before it: an empty plot too.
        let body = if column.is_empty() {
            axis_well_hint(FIND_TAKE_HINT)
        } else {
            spectrum_strip(SpectrumStrip {
                column,
                bin_hz: spec.bin_hz(),
                max_hz: spec.max_hz,
                formants,
                min_ceil_db: None,
            })
        };
        padded(
            column![tab_header("Power spectrum", Some(legend)), body],
            TAB_PADDING,
        )
    })
}

/// `VowelTab`: the F1×F2 vowel chart (take playhead or live).
pub fn vowel_tab<'a>(src: &'a dyn AnalysisSource) -> Element<'a, Message> {
    if src.live_monitor() {
        let (f1, f2) = {
            let m = src.monitor().read();
            (m.current_f1(), m.current_f2())
        };
        return vowel_panel(f1, f2, true);
    }
    with_metrics(src, |m, _| {
        let (f1, f2) = vowel_formants(
            src.position(),
            src.analysis_duration_ms(),
            src.analysis_start_ms(),
            &m,
        );
        vowel_panel(f1, f2, false)
    })
}

/// `PitchTab`: pitch — the live tuner, or the take's Logic-style pitch map.
pub fn pitch_tab<'a>(src: &'a dyn AnalysisSource) -> Element<'a, Message> {
    if src.live_monitor() {
        let tuner = live_tuner(&src.monitor().read());
        return padded(
            column![plain_header("Tuner", Some(live_dot())), tuner],
            TAB_PADDING,
        );
    }
    with_metrics(src, |m, track| {
        let start_ms = src.analysis_start_ms();
        let span_ms = src.analysis_duration_ms();
        let subject = pitch_subject(&track, start_ms, span_ms);
        let position_ms = millis(src.position());
        responsive(move |size| {
            pitch_lane(
                &subject,
                span_ms,
                position_ms,
                132.0,
                false,
                Some(Arc::clone(&m)),
            )
            .height(size.height)
            .take_local(true)
            .into()
        })
        .into()
    })
}

/// The track the Pitch tab hands its lane. The lane derives the metrics'
/// absolute origin from the track's start (its take-local playhead mapping
/// and note readout both subtract it). When the analysis subject is one clip
/// of a multi-clip lane, the metrics are clip-local, so it gets a single-clip
/// view spanning the subject axis instead of the whole lane. A whole-lane
/// subject's axis equals the lane span, so the original track passes through
/// untouched there.
pub fn pitch_subject(track: &Arc<AudioTrack>, start_ms: i64, span_ms: i64) -> Arc<AudioTrack> {
    if start_ms == track.start_ms() && span_ms == track.duration_ms() {
        return Arc::clone(track);
    }
    let mut subject = AudioTrack::clone(track);
    subject.clips = vec![AudioClip {
        start_ms,
        ..AudioClip::new(
            format!("{}-analysis-subject", track.id),
            track
                .primary_clip()
                .map_or("", |c| c.audio_file_path.as_str()),
            span_ms,
        )
    }];
    Arc::new(subject)
}

/// `TimbreTab`: timbre — RING/TILT/CPP/H1−H2 numbers and their time curves
/// (take), or the live numbers.
pub fn timbre_tab<'a>(src: &'a dyn AnalysisSource) -> Element<'a, Message> {
    if src.live_monitor() {
        let bar = live_metrics_bar(&src.monitor().read());
        return padded(
            column![
                plain_header("Timbre", Some(live_dot())),
                bar,
                Space::new().height(12),
                well_hint(TIMBRE_LIVE_HINT),
            ],
            TAB_PADDING,
        );
    }
    with_metrics(src, |m, _| {
        let span_ms = src.analysis_duration_ms();
        let start_ms = src.analysis_start_ms();
        let position = src.position();
        // The curves walk every frame of the take and keep their own cache;
        // the metrics bar above changes on each playhead tick, and the
        // playhead is its own layer.
        let curves = stack![
            canvas_widget(TimbreCurvesPainter {
                metrics: Arc::clone(&m),
                timeline_duration_ms: span_ms,
            })
            .width(Length::Fill)
            .height(Length::Fill),
            playhead(position, span_ms, start_ms, false),
        ];
        column![
            plain_header("Timbre", Some(timbre_legend())),
            metrics_bar(position, &m, span_ms, start_ms),
            Space::new().height(12),
            plot_well(curves),
        ]
        .padding(TAB_PADDING)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    })
}

/// `LtasTab`: the long-term average spectrum (the take's spectral
/// "fingerprint" — brightness + singer's-formant cluster), or the live
/// running average.
pub fn ltas_tab<'a>(src: &'a dyn AnalysisSource) -> Element<'a, Message> {
    if src.live_monitor() {
        let ltas = src.monitor().read().live_ltas();
        return match ltas {
            Some(ltas) if ltas.has_data() => ltas_body(&ltas, true),
            // Titled and marked Live as it will be, the hint in its well (a
            // bare hint, untitled, read as another state).
            _ => padded(
                column![
                    tab_header(
                        LTAS_LIVE_TITLE,
                        Some(
                            row![live_dot(), spectrum_legend(&[])]
                                .spacing(14)
                                .align_y(Vertical::Center)
                                .into()
                        ),
                    ),
                    axis_well_hint(LTAS_LIVE_HINT),
                ],
                TAB_PADDING,
            ),
        };
    }
    with_spectrogram(src, |_, _| {
        // Read before the metrics land, the LTAS is built without its voiced
        // gate, then rebuilt with it: a spectrum that changes under the
        // singer.
        if src.metrics_loading() {
            return studio_hint(ANALYZING_HINT).spinner(true).into();
        }
        match src.selected_ltas() {
            Some(ltas) if ltas.has_data() => ltas_body(&ltas, false),
            _ => studio_hint(or_live(NOTHING_SUNG_HINT)).into(),
        }
    })
}

/// `_dbOrDash`: a stat that cannot be measured reads as a dash; one that
/// can, with a true minus (both of the LTAS tab's run −30 to 0 dB, and
/// read "-14 dB" beside the Timbre tab's "−10.0 dB").
fn db_or_dash(v: f64) -> String {
    if v.is_finite() {
        minus_sign(format!("{} dB", round_to_i64(v)))
    } else {
        "—".to_string()
    }
}

fn ltas_body<'a>(ltas: &Ltas, live: bool) -> Element<'a, Message> {
    // Guarded: Dart's round() threw on NaN / Infinity, which swapped the
    // whole tab for an error widget; an unmeasurable stat reads as a dash
    // like the dock's other readouts.
    let stats = row![
        with_tip(
            readout(Readout::new(
                "Singer\u{2019}s formant",
                db_or_dash(ltas.singers_formant_db)
            )),
            SINGERS_FORMANT_TIP,
        ),
        readout(Readout::new("Brightness α", db_or_dash(ltas.alpha_ratio))),
    ]
    .spacing(READOUT_GAP);
    let strip = SpectrumStrip {
        column: Arc::from(ltas.db.as_slice()),
        bin_hz: ltas.bin_hz,
        max_hz: ltas.max_hz,
        formants: Vec::new(),
        min_ceil_db: None,
    };
    let trailing: Element<'a, Message> = if live {
        row![live_dot(), spectrum_legend(&[])]
            .spacing(14)
            .align_y(Vertical::Center)
            .into()
    } else {
        spectrum_legend(&[])
    };
    column![
        tab_header(
            if live {
                LTAS_LIVE_TITLE
            } else {
                "LTAS · average spectrum"
            },
            Some(trailing),
        ),
        container(stats).padding(ltrb(AXIS_WIDTH, 0.0, 0.0, 10.0)),
        spectrum_strip(strip),
    ]
    .padding(TAB_PADDING)
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// The Vibrato tab with the playhead on no note long enough to measure, in a
/// take that has one. It read "Hold a sustained note on the playhead": an
/// order to sing, where the playhead is what is to move.
pub const FIND_HELD_NOTE_HINT: &str =
    "Move the playhead to a note held for a second or longer to measure its vibrato.";

/// The Vibrato tab of a take with no note long enough to measure, where
/// there is nowhere to move the playhead to.
pub const NO_NOTE_HELD_HINT: &str = "Vibrato is measured on notes held for a second or longer. \
                                     This recording has none.";

/// The Vibrato tab on Live before the mic has heard a note long enough.
const LIVE_VIBRATO_HINT: &str = "Sing and hold a note to measure its vibrato.";

/// `VibratoTab`: the vibrato of the note under the playhead (take), or of
/// the trailing live window.
pub fn vibrato_tab<'a>(src: &'a dyn AnalysisSource) -> Element<'a, Message> {
    if src.live_monitor() {
        let v = {
            let m = src.monitor().read();
            analyze_vibrato_live(
                m.f0_history(),
                m.frame_rate(),
                LIVE_VIBRATO_WINDOW_SEC,
                VibratoOptions::default(),
            )
        };
        return vibrato_body(Some(Arc::new(v)), true, LIVE_VIBRATO_HINT);
    }
    with_metrics(src, |m, _| {
        let v = playhead_vibrato(
            src.position(),
            src.analysis_duration_ms(),
            src.analysis_start_ms(),
            &m,
        );
        let hint = match longest_note_vibrato(&m) {
            Some(_) => FIND_HELD_NOTE_HINT,
            None => NO_NOTE_HELD_HINT,
        };
        vibrato_body(v, false, hint)
    })
}

fn vibrato_body<'a>(v: Option<Arc<Vibrato>>, live: bool, empty_hint: &str) -> Element<'a, Message> {
    let header = vibrato_header(v.as_deref(), live);
    let content: Element<'a, Message> = match v {
        Some(v) if v.deviation_cents.len() > 4 => canvas_widget(VibratoPainter { v })
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
        _ => center(
            text(empty_hint.to_string())
                .size(type_scale::BODY)
                .color(Studio::TEXT_FAINT),
        )
        .into(),
    };
    let trailing: Option<Element<'a, Message>> = live.then(live_dot);
    column![
        plain_header("Vibrato", trailing),
        header,
        Space::new().height(12),
        plot_well(content),
    ]
    .padding(TAB_PADDING)
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// What the vibrato reads as where nobody held a note long enough to have one.
pub const NO_HELD_NOTE: &str = "no held note";

/// Whether a vibrato of `rate_hz` is as quick as a vibrato mostly is, 5 to
/// 7 Hz, by what it reads: 4.99 and 5.01 both read 5.0 Hz.
pub fn is_usual_vibrato_rate(rate_hz: f64) -> bool {
    let read = to_string_as_fixed(rate_hz, 1).parse().unwrap_or(rate_hz);
    (5.0..=7.0).contains(&read)
}

/// Whether a vibrato with this `jitter`, a share of its period, is even: up to
/// 10%, as it reads.
fn is_even(jitter: f64) -> bool {
    round_to_i64(jitter * 100.0) <= 10
}

fn vibrato_header<'a>(v: Option<&Vibrato>, live: bool) -> Element<'a, Message> {
    let v = match v.filter(|v| v.measured()) {
        Some(v) if v.present => v,
        // Nothing measured, where nobody sings, or on Live before a note: not
        // a straight tone.
        None => {
            let why = if live { "no note yet" } else { NO_HELD_NOTE };
            return readout(Readout::new("Detected", "\u{2014}".to_string()).sub(why));
        }
        Some(_) => {
            // Not "Vibrato" again under the tab's own title.
            return readout(Readout::new("Detected", "None".to_string()).sub("straight tone"));
        }
    };
    let mut stats = Row::new().spacing(READOUT_GAP).align_y(Vertical::Top);
    stats = stats
        .push(readout(
            Readout::new("Rate", format!("{} Hz", to_string_as_fixed(v.rate_hz, 1))).status(
                match is_usual_vibrato_rate(v.rate_hz) {
                    true => TUNER_GREEN,
                    false => TUNER_OFF,
                },
            ),
        ))
        .push(readout(Readout::new(
            "Extent",
            format!("±{}¢", round_to_i64(v.extent_cents)),
        )))
        .push(readout(Readout::new(
            "Regularity",
            format!("{}%", round_to_i64(v.regularity * 100.0)),
        )));
    if !v.jitter.is_nan() {
        stats = stats.push(readout(
            Readout::new("Jitter", format!("{}%", round_to_i64(v.jitter * 100.0))).status(
                if is_even(v.jitter) {
                    TUNER_GREEN
                } else {
                    TUNER_OFF
                },
            ),
        ));
    }
    if !v.onset_ms.is_nan() {
        stats = stats.push(readout(Readout::new(
            "Onset",
            format!("{} ms", round_to_i64(v.onset_ms)),
        )));
    }
    stats.wrap().vertical_spacing(8).into()
}

/// `RegisterTab`: the pitch contour colored by register (chest↔head) — an
/// indicator from H1−H2, not a verdict — or the live register meter.
pub fn register_tab<'a>(src: &'a dyn AnalysisSource) -> Element<'a, Message> {
    if src.live_monitor() {
        return live_register_panel(&src.monitor().read());
    }
    with_metrics(src, |m, _| {
        let reg = match src.selected_register() {
            Some(reg) if reg.has_data() => reg,
            _ => return studio_hint(or_live(nothing_sung_in(&m))).into(),
        };
        let range = pitch_range_of(&m);
        let span_ms = src.analysis_duration_ms();
        let start_ms = src.analysis_start_ms();
        let swatches = register_legend(register_shares(&reg));
        let map = stack![
            canvas_widget(RegisterMapPainter {
                metrics: Arc::clone(&m),
                register: reg,
                lo_semi: range.lo,
                hi_semi: range.hi,
                duration_ms: span_ms,
            })
            .width(Length::Fill)
            .height(Length::Fill),
            playhead(src.position(), span_ms, start_ms, false),
        ];
        column![
            plain_header("Register over time", Some(swatches)),
            plot_well(map),
        ]
        .padding(TAB_PADDING)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    })
}

/// The chest, mix and head shares of `reg` in whole percents, as every view
/// reads them ([`whole_shares`]).
pub fn register_shares(reg: &RegisterMap) -> [i64; 3] {
    whole_shares([reg.chest_pct, reg.mix_pct, reg.head_pct])
}

/// `shares` of a whole, in percent, as whole numbers that add up to it: each
/// rounded down, then what is missing given to those that lost the most.
/// Each rounded by itself, three thirds read 33% each, 99 in all.
pub fn whole_shares(shares: [f64; 3]) -> [i64; 3] {
    let mut whole = shares.map(floor_to_i64);
    let missing = round_to_i64(shares.iter().sum()) - whole.iter().sum::<i64>();
    let lost = |i: &usize| shares[*i] - shares[*i].floor();
    let mut most_first = [0, 1, 2];
    most_first.sort_by(|a, b| compare_f64(lost(b), lost(a)));
    for i in most_first.into_iter().take(missing.max(0) as usize) {
        whole[i] += 1;
    }
    whole
}

/// The chest / mix / head key: a swatch and its share each, in the
/// register colours.
fn register_legend<'a>([chest, mix, head]: [i64; 3]) -> Element<'a, Message> {
    legend(vec![
        (
            Swatch::Dot(register_color(Register::Chest)),
            format!("Chest {chest}%"),
        ),
        (
            Swatch::Dot(register_color(Register::Mix)),
            format!("Mix {mix}%"),
        ),
        (
            Swatch::Dot(register_color(Register::Head)),
            format!("Head {head}%"),
        ),
    ])
}

/// `SourceToggle(live: ..., onSelect: ...)`: the dock's Take | Live switch,
/// drawn as `DESIGN.md`'s segmented control at 20 px (a strip's height): a
/// `SEGMENTED` well with an inset outline, the selected segment
/// `SEGMENT_SELECTED` in `TEXT_PRIMARY` medium. Live marks itself with a
/// small `RECORD` dot while it is on (the mic is live). A segment's tap is
/// [`Message::SelectLive`], the selected one's too (as Dart's did).
pub fn source_toggle<'a>(live: bool) -> Element<'a, Message> {
    container(
        row![
            toggle_segment("Take", !live, false, Message::SelectLive(false)),
            toggle_segment("Live", live, live, Message::SelectLive(true)),
        ]
        .align_y(Vertical::Center),
    )
    .padding(2)
    .height(SOURCE_TOGGLE_HEIGHT)
    .style(|_: &Theme| {
        boxed(
            Some(Studio::SEGMENTED),
            theme::radius::WELL,
            Some(Studio::CONTROL_ACTIVE),
        )
    })
    .into()
}

/// The Take/Live toggle's height (a segmented control inside a strip).
const SOURCE_TOGGLE_HEIGHT: f32 = 20.0;

fn toggle_segment<'a>(
    label: &'static str,
    selected: bool,
    live_dot: bool,
    on_tap: Message,
) -> Element<'a, Message> {
    let mut face = row![].spacing(5).align_y(Vertical::Center);
    if live_dot {
        face = face.push(dot(Studio::RECORD, 6.0));
    }
    face = face.push(choice_label(label, type_scale::LABEL, selected));
    button(container(face).center_y(Length::Fill))
        .padding(Padding::from([0, 9]))
        .height(SOURCE_TOGGLE_HEIGHT - 4.0)
        .style(move |_: &Theme, status| button::Style {
            background: selected.then_some(Background::Color(Studio::SEGMENT_SELECTED)),
            text_color: if selected
                || matches!(status, button::Status::Hovered | button::Status::Pressed)
            {
                Studio::TEXT_PRIMARY
            } else {
                Studio::TEXT_SECONDARY
            },
            border: Border {
                radius: Radius::from(theme::radius::SMALL),
                ..Border::default()
            },
            shadow: Shadow::default(),
            snap: true,
        })
        .on_press(on_tap)
        .into()
}

// ------------------------------------------------------ the take spectrogram

/// The take spectrogram stack: image + grid + formant overlay + seek, the
/// playhead going over the well around it ([`spectrogram_tab`]). The image, the overlay, the seek and the playhead all map the
/// same subject axis [start, start + span], so a column, its dots, the
/// moment a tap seeks to and the frame the readouts show agree.
///
/// The still layers keep their own caches: every notification of the
/// screen rebuilds this view, and a playhead tick or a fader tick on any
/// lane must not re-record the overlay — ~225k dots for a 10-minute take —
/// at pointer rate.
fn take_spectro_stack<'a>(
    src: &dyn AnalysisSource,
    state: &VoiceprintState,
    spec: &Arc<Spectrogram>,
    metrics: Option<Arc<VoiceMetrics>>,
) -> Element<'a, Message> {
    let span_ms = src.analysis_duration_ms();
    let start_ms = src.analysis_start_ms();
    // The image of ANOTHER take must not stand in: it would sit over this
    // take's frames, under this take's overlay.
    let image = if state.shows(spec) {
        state.image.view(span_ms)
    } else {
        Space::new().width(Length::Fill).height(Length::Fill).into()
    };
    let mut still = stack![
        container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(fill(Studio::WELL)),
        image,
        canvas_widget(FrequencyGridPainter::new(spec.max_hz))
            .width(Length::Fill)
            .height(Length::Fill),
    ];
    if let Some(m) = metrics {
        still = still.push(
            canvas_widget(FormantTrackPainter {
                metrics: m,
                max_hz: spec.max_hz,
                timeline_duration_ms: span_ms,
            })
            .width(Length::Fill)
            .height(Length::Fill),
        );
    }
    stack![
        still,
        canvas_widget(SeekArea {
            duration_ms: span_ms,
            start_ms,
        })
        .width(Length::Fill)
        .height(Length::Fill),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// The seek gesture over the take spectrogram (Dart's `GestureDetector`,
/// `HitTestBehavior.opaque`): a press seeks to where it lands (its tap-down;
/// Flutter sent it after 100 ms or on release, unless a drag won first), and
/// once the pointer is [`DRAG_SLOP`] across from there, every move of
/// the drag seeks to the pointer — inside the panel or past its edges
/// (clamped to the span).
struct SeekArea {
    duration_ms: i64,
    start_ms: i64,
}

/// A press in progress: where it landed, and whether it became a drag.
#[derive(Debug, Default)]
struct SeekDrag {
    down: Option<Point>,
    dragging: bool,
}

impl SeekArea {
    fn seek(&self, x: f32, width: f32) -> Message {
        Message::Seek(seek_target(
            f64::from(x),
            f64::from(width),
            self.duration_ms,
            self.start_ms,
        ))
    }
}

impl canvas::Program<Message> for SeekArea {
    type State = SeekDrag;

    fn update(
        &self,
        state: &mut SeekDrag,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let at = cursor.position_in(bounds)?;
                *state = SeekDrag {
                    down: Some(at),
                    dragging: false,
                };
                Some(canvas::Action::publish(self.seek(at.x, bounds.width)).and_capture())
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let down = state.down?;
                let at = pointer(cursor)? - (bounds.position() - Point::ORIGIN);
                if !state.dragging {
                    if (at.x - down.x).abs() <= DRAG_SLOP {
                        return None;
                    }
                    state.dragging = true;
                }
                Some(canvas::Action::publish(self.seek(at.x, bounds.width)).and_capture())
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.down.take()?;
                state.dragging = false;
                Some(canvas::Action::capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _: &SeekDrag,
        _: &Renderer,
        _: &Theme,
        _: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        Vec::new()
    }
}

/// `PlayheadLayer(position, timelineDurationMs: span, color:
/// Studio.playhead, showHead, startMs)`.
fn playhead<'a>(
    position: Duration,
    span_ms: i64,
    start_ms: i64,
    show_head: bool,
) -> Element<'a, Message> {
    canvas_widget(PlayheadPainter {
        position_ms: millis(position),
        timeline_duration_ms: span_ms,
        color: Studio::PLAYHEAD,
        show_head,
        start_ms,
    })
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

// --------------------------------------------------------- the live panels

/// `_LiveSpectrogramPanel`: the live-mic spectrogram (the Spectrogram tab in
/// Live mode) — the Live badge, the input level and the legend over the
/// rolling spectrogram and its formant overlay, in a rounded well whose
/// corners show `backdrop`.
fn live_spectrogram_panel<'a>(
    monitor: &'a MonitorService,
    backdrop: Color,
) -> Element<'a, Message> {
    // Read and let go before the spectrogram reads the monitor itself.
    let (level, overlay) = {
        let m = monitor.read();
        (
            m.level(),
            LiveFormantPainter {
                f0: m.f0_history().to_vec(),
                f1: m.f1_history().to_vec(),
                f2: m.f2_history().to_vec(),
                f3: m.f3_history().to_vec(),
                max_hz: m.max_hz(),
            },
        )
    };
    let max_hz = overlay.max_hz;
    let trailing = row![
        live_dot(),
        canvas_widget(MonitorLevel { level }).width(64).height(4),
        Space::new().width(6),
        formant_legend(),
    ]
    .spacing(10)
    .align_y(Vertical::Center);
    let panel = stack![
        live_spectrogram(monitor),
        canvas_widget(overlay)
            .width(Length::Fill)
            .height(Length::Fill),
    ];
    column![
        tab_header("Spectrogram", Some(trailing.into())),
        // `ClipRRect(borderRadius: BorderRadius.circular(6))` over both.
        axis_row(max_hz, rounded_well(panel, backdrop)),
    ]
    .padding(TAB_PADDING)
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// The wells' rounded clip radius (`DESIGN.md`'s wells).
const LIVE_CLIP_RADIUS: f32 = 6.0;

/// `content` as a rounded well: clipped round ([`RoundedCorners`] in
/// `backdrop`, what lies around it) and outlined by an inset 1 px
/// `BORDER_STRONG` line, as `theme::well` draws a well that can clip.
pub(crate) fn rounded_well<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    backdrop: Color,
) -> Element<'a, M> {
    stack![
        content.into(),
        canvas_widget(RoundedCorners {
            radius: LIVE_CLIP_RADIUS,
            backdrop,
        })
        .width(Length::Fill)
        .height(Length::Fill),
        container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_: &Theme| boxed(None, LIVE_CLIP_RADIUS, Some(Studio::BORDER_STRONG))),
    ]
    .into()
}

/// A rounded clip over what lies under it in a stack, drawn as its
/// complement: the four corners outside a rectangle rounded by `radius`
/// (circular arcs, an `RRect`), filled with the opaque `backdrop` that
/// shows there around the clipped box. Takes no input.
pub(crate) struct RoundedCorners {
    pub radius: f32,
    pub backdrop: Color,
}

impl RoundedCorners {
    /// The corners of a `size` box, as one path.
    fn path(&self, size: Size) -> Path {
        let r = self.radius.min(size.width / 2.0).min(size.height / 2.0);
        let (w, h) = (size.width, size.height);
        Path::new(|p| {
            // Each corner: along one edge, round the arc's tangent from
            // the corner, back to it.
            for (corner, along, to) in [
                (Point::ORIGIN, Point::new(r, 0.0), Point::new(0.0, r)),
                (Point::new(w, 0.0), Point::new(w, r), Point::new(w - r, 0.0)),
                (Point::new(w, h), Point::new(w - r, h), Point::new(w, h - r)),
                (Point::new(0.0, h), Point::new(0.0, h - r), Point::new(r, h)),
            ] {
                p.move_to(corner);
                p.line_to(along);
                p.arc_to(corner, to, r);
                p.close();
            }
        })
    }
}

impl<M> canvas::Program<M> for RoundedCorners {
    type State = KeyedCache<(f32, [u32; 4])>;

    fn draw(
        &self,
        cache: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        vec![cache.draw(
            renderer,
            bounds.size(),
            (self.radius, color_key(self.backdrop)),
            |frame| {
                if self.radius > 0.0 {
                    frame.fill(&self.path(bounds.size()), self.backdrop);
                }
            },
        )]
    }
}

/// `_LiveRegisterPanel`: the running chest/mix/head split plus a real-time
/// chest↔head meter driven by the current frame's H1−H2.
fn live_register_panel<'a>(m: &MonitorState) -> Element<'a, Message> {
    let total = m.register_voiced();
    let inv = if total == 0 {
        0.0
    } else {
        100.0 / total as f64
    };
    let h = m.current_h1h2();
    let has_now = h.is_finite();
    let score = if has_now {
        register_score(h, RegisterOptions::default())
    } else {
        f64::NAN
    };
    let now = has_now.then(|| Register::of(score));
    let label = match now {
        None => "—",
        Some(Register::Chest) => "Chest",
        Some(Register::Mix) => "Mix",
        Some(Register::Head) => "Head",
    };
    if total == 0 && !has_now {
        // Titled and marked Live as it will be, the hint in its well.
        return padded(
            column![
                plain_header("Register", Some(live_dot())),
                well_hint(REGISTER_LIVE_HINT),
            ],
            TAB_PADDING,
        );
    }
    let pct = |n: usize| n as f64 * inv;
    let swatches = row![
        live_dot(),
        register_legend(whole_shares([
            pct(m.register_chest()),
            pct(m.register_mix()),
            pct(m.register_head()),
        ])),
    ]
    .spacing(14)
    .align_y(Vertical::Center);
    let label_color = now.map_or(Studio::TEXT_FAINT, register_color);
    let readout = column![
        studio_text(label)
            .size(type_scale::READOUT + 2.0)
            .line_height(Pixels(24.0))
            .font(font::SEMIBOLD)
            .color(label_color),
        Space::new().height(2),
        studio_text(if has_now {
            // A true minus, as every readout's numbers have: drawn as is,
            // a pressed note's read "H1−H2  -3.2 dB".
            format!("H1−H2  {} dB", minus_sign(to_string_as_fixed(h, 1)))
        } else {
            "Hold a sustained note".to_string()
        })
        .size(type_scale::LABEL)
        .line_height(Pixels(type_scale::LINE))
        .tabular()
        .color(Studio::TEXT_FAINT),
        // The meter's marker reaches 3 px above its bar, so the meter's box
        // starts 3 px higher.
        Space::new().height(16.0 - METER_OVERHANG),
        register_meter(score),
    ]
    .align_x(Horizontal::Center);
    column![
        plain_header("Register", Some(swatches.into())),
        plot_well(center(readout)),
    ]
    .padding(TAB_PADDING)
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// How far the register meter's marker reaches above and below its bar.
const METER_OVERHANG: f32 = 3.0;

/// The register meter's bar height.
const METER_BAR: f32 = 6.0;

/// `_RegisterMeter`: a horizontal chest↔head bar with a marker at the
/// current `score` (NaN hides the marker), labelled chest / head. Dart's was
/// a gradient; it shows where chest, mix and head begin.
fn register_meter<'a>(score: f64) -> Element<'a, Message> {
    let end = |label: &'static str| {
        studio_text(label)
            .size(type_scale::AXIS)
            .line_height(Pixels(14.0))
            .color(Studio::TEXT_DISABLED)
    };
    column![
        canvas_widget(RegisterMeterPainter { score })
            .width(Length::Fill)
            .height(METER_BAR + 2.0 * METER_OVERHANG),
        Space::new().height(6.0 - METER_OVERHANG),
        row![end("Chest"), Space::new().width(Length::Fill), end("Head")],
    ]
    .width(280)
    .into()
}

/// `_LiveTuner`: a prominent real-time tuner — the nearest note and a needle
/// that swings left/right with how flat/sharp the live pitch is, centering
/// green when in tune. Driven by the monitor's smoothed tuner F0.
fn live_tuner<'a>(m: &MonitorState) -> Element<'a, Message> {
    let content: Element<'a, Message> = match note_of(m.tuner_f0()) {
        None => center(
            text(PITCH_LIVE_HINT)
                .size(type_scale::BODY)
                .color(Studio::TEXT_FAINT),
        )
        .into(),
        Some(note) => {
            let cents = note.cents;
            let color = lerp_color(
                TUNER_GREEN,
                TUNER_OFF,
                clamp_f64(cents.abs() / 35.0, 0.0, 1.0) as f32,
            );
            row![
                container(
                    studio_text(note.name)
                        .size(type_scale::READOUT + 2.0)
                        .line_height(Pixels(24.0))
                        .font(font::SEMIBOLD)
                        .color(Studio::TEXT_PRIMARY)
                )
                .width(64),
                canvas_widget(TunerDialPainter { cents, color })
                    .width(Length::Fill)
                    .height(Length::Fill),
                container(
                    // As the pitch lane reads a note: signed by the whole
                    // cents shown, so just flat of a note reads "0¢", not
                    // "−0¢".
                    studio_text(cents_str(cents))
                        .size(type_scale::READOUT)
                        .line_height(Pixels(22.0))
                        .font(font::SEMIBOLD)
                        .tabular()
                        .color(color)
                        .align_x(Horizontal::Right)
                )
                .width(64)
                .align_x(Horizontal::Right),
            ]
            .align_y(Vertical::Center)
            .height(Length::Fill)
            .into()
        }
    };
    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .max_height(120)
        .padding([10, 16])
        .style(well_style)
        .into()
}

/// `_LiveMetricsBar`: the live ring / tilt / CPP / H1−H2 readouts with their
/// session averages. F0 is shown prominently by the tuner, so it's dropped
/// here.
fn live_metrics_bar<'a>(m: &MonitorState) -> Element<'a, Message> {
    row![
        metric_chip("Ring", RING_TIP, m.ring(), m.ring_avg(), TIMBRE_RING),
        metric_chip(
            "Tilt",
            "Spectral tilt: higher = brighter/pressed.",
            m.tilt(),
            m.tilt_avg(),
            TIMBRE_TILT,
        ),
        metric_chip(
            "CPP",
            "Cepstral peak prominence: higher = cleaner.",
            m.cpp(),
            m.cpp_avg(),
            TIMBRE_CPP,
        ),
        metric_chip(
            "H1−H2",
            H1H2_TIP,
            m.current_h1h2(),
            m.h1h2_avg(),
            TIMBRE_H1H2
        ),
    ]
    .spacing(READOUT_GAP)
    .align_y(Vertical::Top)
    .into()
}

// ------------------------------------------------------------ the readouts

/// `_MetricsBar`: a compact readout of the take's timbre metrics — ring,
/// tilt, CPP and H1−H2, the curves the tab draws and its legend lists — each
/// showing the value at the playhead plus the take average, after the F0 at
/// the playhead. H1−H2 had a curve and no readout.
fn metrics_bar<'a>(
    position: Duration,
    m: &VoiceMetrics,
    duration_ms: i64,
    start_ms: i64,
) -> Element<'a, Message> {
    let t = local_seconds(position, duration_ms, start_ms);
    // Outside the subject's span every readout reads "—" (NaN), and on an
    // unvoiced frame too, as the curves break there: it read silence's
    // placeholder ("Ring −100.8 dB"). The timbre reads only where its curves
    // draw and its averages count (a steady frame): at a note's ends it read
    // the edge's extreme the curve leaves out. The pitch holds to the note's
    // ends.
    let frame = t.filter(|_| m.frames > 0).map(|t| m.frame_at_time(t));
    let pitch = frame.map_or(f64::NAN, |fr| voiced_value_at(m, &m.f0, fr));
    // Whether the frame is steady is asked once for the four.
    let steady = frame.filter(|&fr| m.is_steady(fr));
    let at = |series: &[f32]| steady.map_or(f64::NAN, |fr| value_at(series, fr));
    row![
        f0_chip(pitch),
        metric_chip(
            "Ring",
            take_timbre_tip(RING_TIP),
            at(&m.ring),
            m.ring_avg,
            TIMBRE_RING,
        ),
        metric_chip(
            "Tilt",
            take_timbre_tip("Spectral tilt: higher = brighter/pressed, lower = darker/breathy"),
            at(&m.tilt),
            m.tilt_avg,
            TIMBRE_TILT,
        ),
        metric_chip(
            "CPP",
            take_timbre_tip("Cepstral peak prominence: higher = cleaner, lower = breathier"),
            at(&m.cpp),
            m.cpp_avg,
            TIMBRE_CPP,
        ),
        metric_chip(
            "H1−H2",
            take_timbre_tip(H1H2_TIP),
            at(&m.h1h2),
            m.h1h2_avg,
            TIMBRE_H1H2
        ),
    ]
    .spacing(READOUT_GAP)
    .align_y(Vertical::Top)
    .into()
}

/// A take's timbre readout's tip: `what` it reads, then where it reads "—"
/// (the frames its curve leaves out too), a sentence ending in a full stop
/// as `what` may. It read "—" beside the pitch on a note's first frames
/// with nothing saying why. The note-change rule leaves in some of the
/// changes in a run or a trill of notes shorter than the 128 ms it reads
/// either side of a change, and of glides of 40 ms or more, and under a
/// vibrato of about ±1.5 semitones cuts some frames of a held note
/// (`note_changes` measures how many): the tip says so rather than promise
/// "—" at every change and a value everywhere else.
pub fn take_timbre_tip(what: &str) -> String {
    let what = what.strip_suffix('.').unwrap_or(what);
    format!(
        "{what}. Reads \u{201C}\u{2014}\u{201D} where no note is held: between notes, and as a \
         note starts, ends or changes pitch. In quick runs, trills and glides between \
         notes, some note changes still show a value, and under a wide vibrato it can \
         read \u{201C}\u{2014}\u{201D} mid-note."
    )
}

/// The F0 readout's tooltip: the frame's pitch, not its note's. A sentence,
/// with its full stop.
const F0_TIP: &str = "Fundamental pitch (F0) of the moment at the playhead, vibrato and \
                      all; the Pitch lane reads the note\u{2019}s median.";

/// The height of a readout (its label, value and sub-line), for its
/// tooltip's placement.
const READOUT_HEIGHT: f32 = 54.0;

/// How wide a readout's tip grows before it wraps.
const READOUT_TIP_WIDTH: f32 = 320.0;

/// A Material tooltip below `target`: its top 6 px below the readout.
fn with_tip<'a>(target: Element<'a, Message>, tip: impl Into<String>) -> Element<'a, Message> {
    material_tooltip(target, tip, READOUT_HEIGHT / 2.0 + 6.0)
        .max_width(READOUT_TIP_WIDTH)
        .into()
}

/// The F0 readout's label. It read "Pitch (F0)" beside the Pitch lane's
/// note at the playhead, and the two read apart (a moment's pitch and a
/// note's median) with neither saying which.
pub const F0_LABEL: &str = "Pitch (F0) at playhead";

/// `_F0Chip`: the F0 (pitch) readout — frequency plus the equal-tempered
/// note name and cents — of the frame at the playhead.
fn f0_chip<'a>(hz: f64) -> Element<'a, Message> {
    let has = !hz.is_nan() && hz > 0.0;
    let mut r = Readout::new(
        F0_LABEL,
        if has {
            format!("{} Hz", round_to_i64(hz))
        } else {
            "—".to_string()
        },
    )
    .swatch(Swatch::Dot(F0_COLOR));
    if has {
        // Its cents as the pitch lane reads a note's.
        let note = note_of(hz).map(|n| format!("{} {}", n.name, cents_str(n.cents)));
        r = r.sub(note.unwrap_or_else(|| "—".to_string()));
    }
    with_tip(readout(r), F0_TIP)
}

/// `_Metric`: one timbre readout — the value at the playhead (or live) and
/// the average, keyed to its curve by `color`. Both in dB: the average read
/// "avg −12.5" under "−10.0 dB", and beside the Summary's "−63 dB".
fn metric_chip<'a>(
    label: &'static str,
    tip: impl Into<String>,
    value: f64,
    avg: f64,
    color: Color,
) -> Element<'a, Message> {
    // Both with a true minus: the value kept a hyphen, which read
    // "-10.0 dB" over "avg −12.5 dB" wherever the reading was read out
    // whole (its label for the widget tree). No reading is a dash, an
    // infinite one too (a silent frame's level): it read "-Infinity dB".
    let fmt = |v: f64| {
        if !v.is_finite() {
            "—".to_string()
        } else {
            minus_sign(format!("{} dB", to_string_as_fixed(v, 1)))
        }
    };
    with_tip(
        readout(
            Readout::new(label, fmt(value))
                .swatch(Swatch::Line(color))
                .sub(format!("avg {}", fmt(avg))),
        ),
        tip,
    )
}

// -------------------------------------------------------------- the chrome

/// The dock tabs' padding.
pub(crate) const TAB_PADDING: Padding = ltrb(16.0, 12.0, 16.0, 16.0);

/// The gap between two readouts in a row.
pub(crate) const READOUT_GAP: f32 = 28.0;

/// `EdgeInsets.fromLTRB`.
const fn ltrb(left: f32, top: f32, right: f32, bottom: f32) -> Padding {
    Padding {
        top,
        right,
        bottom,
        left,
    }
}

/// `Padding(padding: ..., child: ...)` filling the tab.
fn padded<'a>(content: impl Into<Element<'a, Message>>, padding: Padding) -> Element<'a, Message> {
    container(content)
        .padding(padding)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// `Color.lerp(a, b, t)`.
fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let lerp = |x: f32, y: f32| x + (y - x) * t;
    Color {
        r: lerp(a.r, b.r),
        g: lerp(a.g, b.g),
        b: lerp(a.b, b.b),
        a: lerp(a.a, b.a),
    }
}

/// A `size` px circle in `color`.
fn dot<'a>(color: Color, size: f32) -> Element<'a, Message> {
    container(Space::new())
        .width(size)
        .height(size)
        .style(move |_: &Theme| boxed(Some(color), size / 2.0, None))
        .into()
}

/// `_LiveDot`: a small "● Live" badge for live tab headers, in the record
/// colours.
fn live_dot<'a>() -> Element<'a, Message> {
    row![
        dot(Studio::RECORD, 6.0),
        studio_text("Live")
            .size(type_scale::LABEL)
            .line_height(Pixels(type_scale::LINE))
            .font(font::MEDIUM)
            .color(Studio::RECORD_TEXT),
    ]
    .spacing(6)
    .align_y(Vertical::Center)
    .into()
}

/// A plot well (`DESIGN.md`): `WELL`, radius 6, an inset `BORDER_STRONG`
/// outline, filling the rest of the tab.
pub(crate) fn plot_well<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(well_style)
        .into()
}

/// A live tab's word before the mic has given it anything, centred in its
/// plot well under the tab's title and Live badge (as Timbre's and the
/// tuner's).
fn well_hint<'a>(hint: &'static str) -> Element<'a, Message> {
    plot_well(center(
        text(hint).size(type_scale::BODY).color(Studio::TEXT_FAINT),
    ))
}

/// [`well_hint`] where the tab's plot will be, right of its dB axis's
/// column, so it lines up with the title over it as the plot does (Power's
/// and LTAS's on Live until the mic has given a spectrum): the title stood
/// in for the axis, the hint did not.
fn axis_well_hint<'a>(hint: &'static str) -> Element<'a, Message> {
    row![Space::new().width(AXIS_WIDTH), well_hint(hint)]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// The Power tab with the playhead outside the take.
pub const FIND_TAKE_HINT: &str = "Move the playhead into the take to see its spectrum there.";

/// The live tabs' words while the mic has given them nothing yet.
pub const PITCH_LIVE_HINT: &str = "Sing and hold a note to see how in tune it is.";
pub const POWER_LIVE_HINT: &str = "Sing into the mic to see your power spectrum.";
/// Timbre on Live: its numbers are the mic's; its curves are a take's. It
/// said only that the curves were for recorded takes, under an empty take's
/// "Switch to Live to watch your voice as you sing.".
pub const TIMBRE_LIVE_HINT: &str =
    "Sing into the mic to read your timbre live. Its curves are drawn for recorded takes.";
pub const LTAS_LIVE_HINT: &str = "Sing into the mic to build your live average spectrum.";
pub const REGISTER_LIVE_HINT: &str = "Sing into the mic to map your registers live.";

/// The LTAS tab's title on Live.
const LTAS_LIVE_TITLE: &str = "LTAS · running average";

/// The least height the Vowel, Range and Dynamics tabs lay out in, their
/// padding included: their readouts and a usable chart.
pub(crate) const PLOT_TAB_MIN_HEIGHT: f32 = 224.0;

/// A tab `content` laid out at least [`PLOT_TAB_MIN_HEIGHT`] tall: on a
/// dock shorter than that it scrolls, as the Summary does. At the dock's
/// least height these tabs cut their readouts off or crushed their chart
/// to a line. `tab` names the tab: its scroll view's id, and the key its
/// state is kept by, so each tab opens at its top (drawn in the same place,
/// one tab opened scrolled where the last was left).
pub(crate) fn scrolls_when_short<'a, M: 'a>(
    tab: &'static str,
    content: impl Fn() -> Element<'a, M> + 'a,
) -> Element<'a, M> {
    keyed(
        tab,
        responsive(move |size| {
            if size.height >= PLOT_TAB_MIN_HEIGHT {
                return content();
            }
            scrollable(
                container(content())
                    .width(Length::Fill)
                    .height(PLOT_TAB_MIN_HEIGHT),
            )
            .id(iced::widget::Id::new(tab))
            .fading()
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        }),
    )
}

/// [`plot_well`]'s look.
fn well_style(theme: &Theme) -> container::Style {
    theme::well(theme::radius::WELL)(theme)
}

/// What a legend entry's or a readout's key is: a dot (a series of dots),
/// a short line (a curve) or a block (an area).
#[derive(Debug, Clone, Copy)]
pub(crate) enum Swatch {
    Dot(Color),
    Line(Color),
    Block(Color),
}

fn swatch<'a, M: 'a>(s: Swatch) -> Element<'a, M> {
    let (w, h, r, color) = match s {
        Swatch::Dot(c) => (6.0, 6.0, 3.0, c),
        Swatch::Line(c) => (10.0, 2.0, 1.0, c),
        Swatch::Block(c) => (8.0, 8.0, 2.0, c),
    };
    container(Space::new().width(w).height(h))
        .style(move |_: &Theme| boxed(Some(color), r, None))
        .into()
}

/// A legend (`DESIGN.md`: small swatches and 11 px text), 12 px between
/// entries.
pub(crate) fn legend<'a, M: 'a>(entries: Vec<(Swatch, String)>) -> Element<'a, M> {
    Row::with_children(entries.into_iter().map(|(s, label)| {
        row![
            swatch(s),
            studio_text(label)
                .size(type_scale::LABEL)
                .line_height(Pixels(type_scale::LINE))
                .color(Studio::TEXT_SECONDARY),
        ]
        .spacing(6)
        .align_y(Vertical::Center)
        .into()
    }))
    .spacing(12)
    .align_y(Vertical::Center)
    .into()
}

/// A readout (`DESIGN.md`): an 11 px `TEXT_SECONDARY` label (after its
/// swatch, before a verdict dot), the value 18 px semibold tabular with its
/// unit 11 px `TEXT_FAINT`, and an optional 11 px `TEXT_FAINT` sub-line.
pub(crate) struct Readout {
    label: String,
    value: String,
    sub: Option<String>,
    swatch: Option<Swatch>,
    status: Option<Color>,
    whole: bool,
}

impl Readout {
    pub(crate) fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            sub: None,
            swatch: None,
            status: None,
            whole: false,
        }
    }

    /// The value has no unit to split off ("A3 – E5"): all of it at the
    /// readout size.
    pub(crate) fn whole(mut self) -> Self {
        self.whole = true;
        self
    }

    /// A sub-line under the value.
    pub(crate) fn sub(mut self, sub: impl Into<String>) -> Self {
        self.sub = Some(sub.into());
        self
    }

    /// A key before the label (the series it reads).
    pub(crate) fn swatch(mut self, swatch: Swatch) -> Self {
        self.swatch = Some(swatch);
        self
    }

    /// A verdict dot after the label.
    pub(crate) fn status(mut self, color: Color) -> Self {
        self.status = Some(color);
        self
    }
}

/// See [`Readout`]. The value reads as a whole ("5.6 Hz") for the widget
/// tree.
pub(crate) fn readout<'a, M: 'a>(r: Readout) -> Element<'a, M> {
    let mut label = row![].spacing(6).align_y(Vertical::Center);
    if let Some(s) = r.swatch {
        label = label.push(swatch(s));
    }
    label = label.push(
        studio_text(r.label)
            .size(type_scale::LABEL)
            .line_height(Pixels(type_scale::LINE))
            .color(Studio::TEXT_SECONDARY),
    );
    if let Some(color) = r.status {
        label = label.push(swatch(Swatch::Dot(color)));
    }
    let value: Element<'a, M> = if r.whole {
        studio_text(r.value)
            .size(type_scale::READOUT)
            .line_height(Pixels(22.0))
            .font(font::SEMIBOLD)
            .tabular()
            .color(Studio::TEXT_PRIMARY)
            .into()
    } else {
        value_line(&r.value)
    };
    let mut col = column![label, value];
    if let Some(sub) = r.sub {
        col = col.push(
            studio_text(sub)
                .size(type_scale::LABEL)
                .line_height(Pixels(type_scale::LINE))
                .tabular()
                .color(Studio::TEXT_FAINT),
        );
    }
    col.into()
}

/// A reading as `DESIGN.md`'s big readout: the number 18 px semibold
/// tabular (a typographic minus), its unit 11 px `TEXT_FAINT` after it.
fn value_line<'a, M: 'a>(value: &str) -> Element<'a, M> {
    // The whole reading with a true minus, the number shown and the label
    // it reads by alike: only the number's own leading hyphen was turned,
    // so the label read "-14 dB" under a shown "−14", and a "-0.0" read
    // "−0.0".
    let value = minus_sign(value);
    let (number, unit) = split_unit(&value);
    let shown = number.to_string();
    let plain = unit.is_empty();
    let mut line = row![studio_text(shown)
        .size(type_scale::READOUT)
        .line_height(Pixels(22.0))
        .font(font::SEMIBOLD)
        .tabular()
        .color(Studio::TEXT_PRIMARY)]
    .spacing(if unit == "%" || unit == "¢" { 1 } else { 3 })
    .align_y(Vertical::Bottom);
    if !unit.is_empty() {
        line = line.push(
            container(
                studio_text(unit.to_string())
                    .size(type_scale::LABEL)
                    .line_height(Pixels(type_scale::LINE))
                    .color(Studio::TEXT_FAINT),
            )
            .padding(Padding {
                bottom: 2.0,
                ..Padding::ZERO
            }),
        );
    }
    if plain {
        line.into()
    } else {
        labelled(line, value)
    }
}

/// `_TabHeader`: a tab's header row, indented past the frequency axis (see
/// [`header_row`]).
fn tab_header<'a>(label: &str, trailing: Option<Element<'a, Message>>) -> Element<'a, Message> {
    header_row(label, trailing, AXIS_WIDTH)
}

/// The header row of a tab with no frequency axis: flush with its content.
fn plain_header<'a>(label: &str, trailing: Option<Element<'a, Message>>) -> Element<'a, Message> {
    header_row(label, trailing, 0.0)
}

/// A dock tab's 24 px header row, `indent` in from the tab's padding: its
/// title (11 px semibold `TEXT_SECONDARY`, sentence case; it ellipsizes in
/// what `trailing` leaves it), then `trailing` (a legend, the live badge)
/// at its right end; 6 px above what follows.
pub(crate) fn header_row<'a, M: 'a>(
    label: &str,
    trailing: Option<Element<'a, M>>,
    indent: f32,
) -> Element<'a, M> {
    let mut header = row![container(cap_label(label).ellipsis(1)).width(Length::Fill)]
        .spacing(12)
        .align_y(Vertical::Center);
    if let Some(trailing) = trailing {
        header = header.push(trailing);
    }
    container(header)
        .height(24 + 6)
        .align_y(Vertical::Top)
        .padding(ltrb(indent, 4.0, 0.0, 6.0))
        .into()
}

/// `_FormantLegend`: the color key for the F0 and F1/F2/F3 tracks drawn on
/// the spectrogram, and its shaded singer's-formant band (keyed as the
/// power spectrum keys it; it had no entry).
fn formant_legend<'a>() -> Element<'a, Message> {
    legend(vec![
        (Swatch::Dot(F0_COLOR), "F0".to_string()),
        (Swatch::Dot(FORMANT_COLORS[0]), "F1".to_string()),
        (Swatch::Dot(FORMANT_COLORS[1]), "F2".to_string()),
        (Swatch::Dot(FORMANT_COLORS[2]), "F3".to_string()),
        (
            Swatch::Block(wash_key(SINGERS_FORMANT_BAND)),
            "Singer\u{2019}s formant".to_string(),
        ),
    ])
}

/// The key of a translucent `wash`, as it reads over a well.
fn wash_key(wash: Color) -> Color {
    lerp_color(Studio::WELL, Color { a: 1.0, ..wash }, wash.a * 2.2)
}

/// The power spectrum's key: the formant markers drawn now (of `formants`,
/// Hz: those found), the spectrum, its envelope and the singer's-formant
/// band. A formant not found draws no marker, and listed all the same it
/// read as missing from the chart ("F3", with no F3 line). The markers come
/// first, so the keys always there keep their place at the right as these
/// come and go.
fn spectrum_legend<'a>(formants: &[f64]) -> Element<'a, Message> {
    let mut entries: Vec<(Swatch, String)> = formants
        .iter()
        .take(3)
        .enumerate()
        // The painter's own test for a marker.
        .filter(|(_, hz)| !hz.is_nan() && **hz > 0.0)
        .map(|(i, _)| (Swatch::Line(FORMANT_COLORS[i]), format!("F{}", i + 1)))
        .collect();
    entries.push((
        Swatch::Block(wash_key(SPECTRUM_FILL)),
        "Spectrum".to_string(),
    ));
    entries.push((Swatch::Line(SPECTRUM_ENVELOPE), "Envelope".to_string()));
    entries.push((
        Swatch::Block(wash_key(SINGERS_FORMANT_BAND)),
        "Singer\u{2019}s formant".to_string(),
    ));
    legend(entries)
}

/// `_TimbreLegend`: the color key for the timbre time curves.
fn timbre_legend<'a>() -> Element<'a, Message> {
    legend(vec![
        (Swatch::Line(TIMBRE_RING), "Ring".to_string()),
        (Swatch::Line(TIMBRE_TILT), "Tilt".to_string()),
        (Swatch::Line(TIMBRE_CPP), "CPP".to_string()),
        (Swatch::Line(TIMBRE_H1H2), "H1−H2".to_string()),
    ])
}

/// `_AxisRow`: a frequency axis on the left and `child` on the right.
fn axis_row<'a>(max_hz: f64, child: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    row![
        canvas_widget(FreqAxisPainter { max_hz })
            .width(AXIS_WIDTH)
            .height(Length::Fill),
        container(child).width(Length::Fill).height(Length::Fill),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// `_vowelPanel`: the F1×F2 vowel chart (1.3 wide for 1 tall) as tall as the
/// tab, with the readouts at the playhead beside it, the pair centred
/// across the dock; it scrolls on a short dock ([`scrolls_when_short`]).
fn vowel_panel<'a>(f1: f64, f2: f64, live: bool) -> Element<'a, Message> {
    scrolls_when_short("dock-vowel", move || vowel_panel_body(f1, f2, live))
}

fn vowel_panel_body<'a>(f1: f64, f2: f64, live: bool) -> Element<'a, Message> {
    let body = responsive(move |size| {
        let room = Size::new(
            (size.width - VOWEL_READOUTS_WIDTH - VOWEL_GAP - VOWEL_AXIS).max(0.0),
            (size.height - VOWEL_AXIS).max(0.0),
        );
        let (w, h) = aspect_fit(room, 1.3);
        // The axes named beside and under the chart: it showed only its
        // reference vowels, and which way each formant ran was the
        // singer's guess.
        let chart = column![
            row![
                canvas_widget(RotatedLabel {
                    label: VOWEL_F1_AXIS
                })
                .width(VOWEL_AXIS)
                .height(h),
                container(
                    canvas_widget(VowelSpacePainter { f1, f2 })
                        .width(Length::Fill)
                        .height(Length::Fill),
                )
                .padding(10)
                .width(w)
                .height(h)
                .style(well_style),
            ],
            container(
                studio_text(VOWEL_F2_AXIS)
                    .size(type_scale::AXIS)
                    .color(Studio::TEXT_DISABLED)
                    .ellipsis(1),
            )
            .padding(Padding {
                left: VOWEL_AXIS,
                ..Padding::ZERO
            })
            .center_x(VOWEL_AXIS + w)
            .height(VOWEL_AXIS)
            .align_y(Vertical::Center),
        ];
        center(
            row![
                chart,
                Space::new().width(VOWEL_GAP),
                // Down to the F2 axis's line, the key level with it.
                vowel_readouts(f1, f2, h + VOWEL_AXIS),
            ]
            .height(h + VOWEL_AXIS),
        )
        .into()
    });
    let trailing: Option<Element<'a, Message>> = live.then(live_dot);
    column![plain_header("Vowel space · F1 × F2", trailing), body]
        .padding(TAB_PADDING)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// The vowel chart's readouts beside it and its F2 axis, `height` tall:
/// the vowel nearest, F1 and F2 at the playhead (or live), and the chart's
/// key at the foot. F1 and F2 have no sub-line: the chart's axes say what
/// each measures (they read "openness" and "frontness", with no room for
/// the vowel).
fn vowel_readouts<'a>(f1: f64, f2: f64, height: f32) -> Element<'a, Message> {
    let known = |v: f64| v.is_finite() && v > 0.0;
    let hz = |v: f64| {
        if known(v) {
            format!("{} Hz", round_to_i64(v))
        } else {
            "—".to_string()
        }
    };
    // Named as the Vocal tract tab's vowel map names it ("Vowel · “oh”"),
    // by its rule: the tab named none, beside a map that did.
    let vowel = if known(f1) && known(f2) {
        quoted_vowel(f1 as f32, f2 as f32)
    } else {
        "—".to_string()
    };
    column![
        readout(Readout::new(VOWEL_LABEL, vowel).whole()),
        readout(Readout::new("F1", hz(f1))),
        readout(Readout::new("F2", hz(f2))),
        Space::new().height(Length::Fill),
        legend(vec![
            (Swatch::Dot(Studio::TEXT_PRIMARY), "Now".to_string()),
            (Swatch::Dot(Studio::TEXT_DISABLED), "Reference".to_string()),
        ]),
    ]
    .spacing(10)
    .width(VOWEL_READOUTS_WIDTH)
    .height(height)
    .into()
}

/// The vowel readouts' column, and its gap from the chart.
const VOWEL_READOUTS_WIDTH: f32 = 140.0;
const VOWEL_GAP: f32 = 24.0;

/// The Vowel tab's readout of the vowel nearest.
pub const VOWEL_LABEL: &str = "Vowel";

/// The vowel chart's axes: F1 runs down (more open lower), F2 right to
/// left (more front leftward), each arrow pointing the way it grows. The
/// F1 one reads bottom to top, beside the chart.
pub const VOWEL_F1_AXIS: &str = "\u{2190} Openness (F1)";
pub const VOWEL_F2_AXIS: &str = "\u{2190} Frontness (F2)";

/// The band beside and under the vowel chart its axes' names sit in.
const VOWEL_AXIS: f32 = 16.0;

/// `AspectRatio(aspectRatio: ratio)` in a box of `size`: as wide as fits,
/// then as tall as the ratio allows.
fn aspect_fit(size: Size, ratio: f32) -> (f32, f32) {
    let w = size.width.min(size.height * ratio).max(0.0);
    (w, w / ratio)
}

/// `_SpectrumStrip`'s parameters.
struct SpectrumStrip {
    column: Arc<[f32]>,
    bin_hz: f64,
    max_hz: f64,
    formants: Vec<f64>,
    min_ceil_db: Option<f64>,
}

/// The band at the foot of a spectrum strip's well its kHz labels sit in,
/// under the plot: the spectrum, its fill and its markers ran down through
/// the labels and struck them through, worst at the dock's least height.
pub const SPECTRUM_LABEL_BAND: f32 = 18.0;

/// `_SpectrumStrip`: a power-spectrum panel — a rotated "dB" in the axis
/// column, the spectrum and its kHz labels in a plot well, the spectrum in
/// the well above its labels' band ([`SPECTRUM_LABEL_BAND`]).
fn spectrum_strip<'a>(s: SpectrumStrip) -> Element<'a, Message> {
    let mut painter = PowerSpectrumPainter::new(s.column, s.bin_hz, s.max_hz);
    painter.formants = s.formants;
    painter.min_ceil_db = s.min_ceil_db;
    let well = stack![
        column![
            canvas_widget(painter)
                .width(Length::Fill)
                .height(Length::Fill),
            Space::new().height(SPECTRUM_LABEL_BAND),
        ],
        canvas_widget(FreqAxisLabels { max_hz: s.max_hz })
            .width(Length::Fill)
            .height(Length::Fill),
    ];
    row![
        canvas_widget(RotatedLabel { label: "dB" })
            .width(AXIS_WIDTH)
            .height(Length::Fill),
        plot_well(well),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

// --------------------------------------------------------------- painters

/// An axis label (`DESIGN.md`: 10 px regular, tabular) at `position`,
/// aligned as given, in `color`: Inter with tabular figures, on its own
/// line.
fn label_text(
    content: String,
    position: Point,
    color: Color,
    align_x: Alignment,
    align_y: Vertical,
) -> canvas::Text {
    canvas::Text {
        content,
        position,
        color,
        size: Pixels(type_scale::AXIS),
        line_height: text::NATURAL,
        font: tabular_font(font::REGULAR),
        align_x,
        align_y,
        ..canvas::Text::default()
    }
}

/// `_FreqAxisPainter`: the frequency axis — `1 kHz`, `2 kHz`, … in
/// `TEXT_FAINT` ([`khz_label`]), right-aligned 6 px from its edge at each
/// kHz's height; one at the very top hangs from it, as the first and the
/// last under a spectrum keep inside its sides ([`freq_axis_labels`]). The
/// Mac's renderer cuts a canvas's text at its edge, and "5 kHz" in half.
struct FreqAxisPainter {
    max_hz: f64,
}

impl<M> canvas::Program<M> for FreqAxisPainter {
    type State = KeyedCache<u64>;

    fn draw(
        &self,
        state: &KeyedCache<u64>,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        vec![state.draw(renderer, size, self.max_hz.to_bits(), |frame| {
            // A non-finite top would never end the walk.
            if !self.max_hz.is_finite() {
                return;
            }
            let mut hz = 1000.0;
            while hz <= self.max_hz {
                let y = f64::from(size.height) * (1.0 - hz / self.max_hz);
                let (y, align_y) = match y as f32 {
                    y if y < type_scale::AXIS / 2.0 => (0.0, Vertical::Top),
                    y => (y, Vertical::Center),
                };
                frame.fill_text(label_text(
                    khz_label(round_to_i64(hz / 1000.0)),
                    Point::new(size.width - 6.0, y),
                    Studio::TEXT_FAINT,
                    Alignment::Right,
                    align_y,
                ));
                hz += 1000.0;
            }
        })]
    }
}

/// A frequency axis's label for `k` kHz, "1 kHz": the spectrogram's axis
/// read "1k" beside the power spectrum's and the LTAS's "1 kHz", and a bare
/// "k" reads as a thousand of something rather than a frequency.
pub fn khz_label(k: i64) -> String {
    format!("{k} kHz")
}

/// Where `_FreqAxisLabels` puts each kHz label under a `width`-wide
/// spectrum: `(k, x, alignment)` for k = 0 ..= ⌊max_hz / 1000⌋, at each kHz's
/// actual position (0 → left edge, `max_hz` → right edge) so they line up
/// with the curve instead of being crammed together; the first starts at its
/// x, the last ends at it, the rest centre on it.
pub fn freq_axis_labels(max_hz: f64, width: f64) -> Vec<(i64, f64, Alignment)> {
    // A non-finite top would never end the walk.
    if !max_hz.is_finite() {
        return Vec::new();
    }
    let max_khz = floor_to_i64(max_hz / 1000.0);
    (0..=max_khz)
        .map(|k| {
            let x = clamp_f64(k as f64 * 1000.0 / max_hz * width, 0.0, width);
            let align = if k == 0 {
                Alignment::Left
            } else if k == max_khz {
                Alignment::Right
            } else {
                Alignment::Center
            };
            (k, x, align)
        })
        .collect()
}

/// `_FreqAxisLabels`: the kHz labels along the power spectrum's bottom edge
/// (see [`freq_axis_labels`]) in `TEXT_DISABLED`, 6 px in from the well's
/// sides and 4 above its foot.
struct FreqAxisLabels {
    max_hz: f64,
}

impl<M> canvas::Program<M> for FreqAxisLabels {
    type State = KeyedCache<u64>;

    fn draw(
        &self,
        state: &KeyedCache<u64>,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        vec![state.draw(renderer, size, self.max_hz.to_bits(), |frame| {
            for (k, x, align) in freq_axis_labels(self.max_hz, f64::from(size.width)) {
                let inset = match align {
                    Alignment::Left => 6.0,
                    Alignment::Right => -6.0,
                    _ => 0.0,
                };
                frame.fill_text(label_text(
                    khz_label(k),
                    Point::new(x as f32 + inset, size.height - 4.0),
                    Studio::TEXT_DISABLED,
                    align,
                    Vertical::Bottom,
                ));
            }
        })]
    }
}

/// `RotatedBox(quarterTurns: 3, child: Text(label))`, centred: the label
/// reads bottom to top, in `TEXT_DISABLED`.
struct RotatedLabel {
    label: &'static str,
}

impl<M> canvas::Program<M> for RotatedLabel {
    type State = KeyedCache<&'static str>;

    fn draw(
        &self,
        cache: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        vec![cache.draw(renderer, bounds.size(), self.label, |frame| {
            frame.translate(Vector::new(bounds.width / 2.0, bounds.height / 2.0));
            frame.rotate(-FRAC_PI_2);
            frame.fill_text(label_text(
                self.label.to_string(),
                Point::ORIGIN,
                Studio::TEXT_DISABLED,
                Alignment::Center,
                Vertical::Center,
            ));
        })]
    }
}

/// `_MonitorLevel`: the live input level as a meter bar (`DESIGN.md`'s
/// meter colours at its level: green, then warn, then record) filling its
/// share of a rounded inset track (clipped to the track's rounded corners).
struct MonitorLevel {
    level: f64,
}

impl<M> canvas::Program<M> for MonitorLevel {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        let mut frame = Frame::new(renderer, size);
        let r = 4.0f32.min(size.height / 2.0);
        frame.fill(
            &Path::rounded_rectangle(Point::ORIGIN, size, Radius::from(r)),
            Studio::INSET,
        );
        let w = clamp_f64(self.level, 0.0, 1.0) as f32 * size.width;
        if w > 0.0 {
            // The track's rounded clip: the bar's left corners follow the
            // track's; its right ones only where it reaches the track's.
            let left = r.min(w / 2.0);
            let right = (r - (size.width - w)).clamp(0.0, left);
            frame.fill(
                &Path::rounded_rectangle(
                    Point::ORIGIN,
                    Size::new(w, size.height),
                    Radius {
                        top_left: left,
                        top_right: right,
                        bottom_right: right,
                        bottom_left: left,
                    },
                ),
                meter_color(self.level as f32),
            );
        }
        vec![frame.into_geometry()]
    }
}

/// `_TimbreCurvesPainter`: RING/TILT/CPP/H1−H2 over time, each auto-scaled to
/// its own range, at least its least span ([`RING_SPAN_DB`] and the rest),
/// so all four are visible together (shape matters, not absolute level).
struct TimbreCurvesPainter {
    metrics: Arc<VoiceMetrics>,
    timeline_duration_ms: i64,
}

/// The timbre curves' canvas state: their recording, and the steady frames
/// of the take they were drawn over ([`steady_mask`]), kept for the next
/// recording of the same analysis (a resize). Each of the four curves
/// worked the mask out again, every frame of the take and its note changes,
/// on every recording.
#[derive(Default)]
struct TimbreCurvesState {
    curves: KeyedCache<(Same<VoiceMetrics>, i64)>,
    steady: RefCell<Option<(Same<VoiceMetrics>, Vec<bool>)>>,
}

impl TimbreCurvesState {
    /// The steady frames of `m`, worked out once per analysis: a new one (a
    /// re-analysis, a clip added to the lane) is a new `Arc`.
    fn steady(&self, m: &Arc<VoiceMetrics>) -> Ref<'_, [bool]> {
        let key = Same(Arc::clone(m));
        let kept = matches!(&*self.steady.borrow(), Some((k, _)) if *k == key);
        if !kept {
            *self.steady.borrow_mut() = Some((key, steady_mask(m)));
        }
        Ref::map(self.steady.borrow(), |kept| {
            kept.as_ref().map_or(&[][..], |(_, mask)| mask.as_slice())
        })
    }
}

#[cfg(test)]
thread_local! {
    /// How many times the timbre curves worked out a take's steady frames,
    /// on this thread.
    static STEADY_MASKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The steady frames of `m` ([`VoiceMetrics::steady_frames`]), counted in
/// tests.
fn steady_mask(m: &VoiceMetrics) -> Vec<bool> {
    #[cfg(test)]
    STEADY_MASKS.with(|n| n.set(n.get() + 1));
    m.steady_frames()
}

/// Curve `c`'s value at frame `fr` where the frame is voiced
/// ([`VoiceMetrics::is_voiced`]), else NaN.
fn voiced_value_at(m: &VoiceMetrics, c: &[f32], fr: usize) -> f64 {
    if m.is_voiced(fr) {
        value_at(c, fr)
    } else {
        f64::NAN
    }
}

/// The polylines of curve `c` of `m` in a `size` box spanning `duration_ms`:
/// one per run of `steady` frames with finite values
/// ([`VoiceMetrics::steady_frames`], worked out once for all four curves:
/// each run of voiced frames, cut at each note change inside it, less the
/// frames at its ends and the change's; an unvoiced frame or a non-finite
/// value breaks the line: the gaps between notes drew as full-height
/// blocks; a note's ends and a legato change drew as spikes to the top, and
/// set a range that squashed the note flat), each point at its frame's
/// time, the curve scaled to its own range over those frames, or to
/// `min_span` centred on it where the range is smaller, with 7% top/bottom
/// padding so it doesn't touch the edges. Each curve filled the plot from
/// its own lowest value to its highest, so a tilt that held two values a
/// fraction of a dB apart lay along the top on one note and the bottom on
/// the next, and an H1−H2 that moved a few dB swung the whole height.
/// Nothing for an empty curve, nor for a flat one with no `min_span`. Each
/// line has as many points as its pixels can show ([`thinned_line`]).
pub fn timbre_curve(
    m: &VoiceMetrics,
    steady: &[bool],
    c: &[f32],
    min_span: f64,
    duration_ms: i64,
    size: Size,
) -> Vec<Vec<Point>> {
    let frames = m.frames;
    if frames == 0 || duration_ms <= 0 {
        return Vec::new();
    }
    let (w, h) = (f64::from(size.width), f64::from(size.height));
    // Each run's values, held to its pixels: the lowest and the highest of
    // all are among them.
    let mut runs: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut run = Vec::new();
    for fr in 0..frames {
        let v = if steady.get(fr) == Some(&true) {
            value_at(c, fr)
        } else {
            f64::NAN
        };
        if v.is_finite() {
            let at = m.time_of_frame(fr as i64) * 1000.0 / duration_ms as f64;
            let x = clamp_f64(at, 0.0, 1.0) * w;
            run.push((curve_step(x), (x, v)));
        } else if !run.is_empty() {
            runs.push(thinned_line(run.drain(..)));
        }
    }
    runs.push(thinned_line(run));
    let (mut mn, mut mx) = (f64::INFINITY, f64::NEG_INFINITY);
    for &(_, v) in runs.iter().flatten() {
        mn = mn.min(v);
        mx = mx.max(v);
    }
    // Never NaN (only finite values are taken): no range is a flat curve,
    // or none at all.
    if mx < mn || (mx == mn && min_span <= 0.0) {
        return Vec::new();
    }
    let span = (mx - mn).max(min_span);
    let mn = (mn + mx - span) / 2.0;
    let y = |v: f64| (1.0 - (v - mn) / span) * h * 0.86 + h * 0.07;
    let point = |&(x, v): &(f64, f64)| Point::new(x as f32, y(v) as f32);
    runs.iter()
        .filter(|run| !run.is_empty())
        .map(|run| run.iter().map(point).collect())
        .collect()
}

#[cfg(test)]
thread_local! {
    /// How many times the timbre curves and the register map recorded their
    /// geometry, on this thread.
    static STILL_LAYER_DRAWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts a still layer's recording (tests only).
fn recorded() {
    #[cfg(test)]
    STILL_LAYER_DRAWS.with(|n| n.set(n.get() + 1));
}

impl<M> canvas::Program<M> for TimbreCurvesPainter {
    type State = TimbreCurvesState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        let key = (Same(Arc::clone(&self.metrics)), self.timeline_duration_ms);
        vec![state.curves.draw(renderer, size, key, |frame| {
            recorded();
            let m = &self.metrics;
            let steady = state.steady(m);
            for (curve, span, color) in [
                (&m.cpp, CPP_SPAN_DB, TIMBRE_CPP),
                (&m.tilt, TILT_SPAN_DB, TIMBRE_TILT),
                (&m.ring, RING_SPAN_DB, TIMBRE_RING),
                (&m.h1h2, H1H2_SPAN_DB, TIMBRE_H1H2),
            ] {
                let duration_ms = self.timeline_duration_ms;
                let runs = timbre_curve(m, &steady, curve, span, duration_ms, size);
                if runs.is_empty() {
                    continue;
                }
                let path = Path::new(|b| {
                    for run in &runs {
                        let mut points = run.iter();
                        if let Some(&first) = points.next() {
                            b.move_to(first);
                        }
                        for &p in points {
                            b.line_to(p);
                        }
                    }
                });
                frame.stroke(&path, Stroke::default().with_color(color).with_width(1.2));
            }
        })]
    }
}

/// `_VibratoPainter`: the vibrato pitch-deviation waveform (cents around 0).
struct VibratoPainter {
    v: Arc<Vibrato>,
}

impl<M> canvas::Program<M> for VibratoPainter {
    type State = KeyedCache<Same<Vibrato>>;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        vec![
            state.draw(renderer, size, Same(Arc::clone(&self.v)), |frame| {
                let dev = &self.v.deviation_cents;
                let n = dev.len();
                if n < 2 {
                    return;
                }
                let (w, h) = (f64::from(size.width), f64::from(size.height));
                let mid_y = h / 2.0;
                let extent = self.v.extent_cents;
                let amp = (if extent <= 0.0 { 50.0 } else { extent }) * 1.6;
                let y = |cents: f64| mid_y - clamp_f64(cents / amp, -1.0, 1.0) * (h * 0.42);
                // The ±extent guides (`GRID`), then the 0¢ line
                // (`GRID_STRONG`), each on a whole pixel.
                let line = |frame: &mut Frame, at: f64, color: Color| {
                    let at = (at as f32).round() + 0.5;
                    frame.stroke(
                        &Path::line(Point::new(0.0, at), Point::new(w as f32, at)),
                        Stroke::default().with_color(color).with_width(1.0),
                    );
                };
                if extent > 0.0 {
                    line(frame, y(extent), Studio::GRID);
                    line(frame, y(-extent), Studio::GRID);
                }
                line(frame, mid_y, Studio::GRID_STRONG);
                let path = Path::new(|b| {
                    for (i, &c) in dev.iter().enumerate() {
                        let p = Point::new(
                            (i as f64 / (n - 1) as f64 * w) as f32,
                            y(f64::from(c)) as f32,
                        );
                        if i == 0 {
                            b.move_to(p);
                        } else {
                            b.line_to(p);
                        }
                    }
                });
                frame.stroke(
                    &path,
                    Stroke::default().with_color(DATA_LINE).with_width(1.4),
                );
            }),
        ]
    }
}

/// One batch of the register map: the dots of one register, in frame order.
#[derive(Debug, Clone, PartialEq)]
pub struct RegisterBatch {
    pub color: Color,
    pub dots: Vec<Dot>,
}

/// The register map's dots' radius.
const REGISTER_DOT: f32 = 1.4;

/// The dots `_RegisterMapPainter` draws in a `size` box: each voiced frame
/// (an F0 and a register score) at its pitch (semitone Y between `lo_semi`
/// and `hi_semi`) and time, in the colour of the register it counts as —
/// one batch per register, from chest to head. Dart coloured it along a
/// chest→head gradient, while the legend and its shares went by the three: a
/// take all in head read "Head 100%" under a curve in mix's colour. A batch
/// is drawn at once ([`draw_dots`]), its dots as few as show the same
/// ([`merged_dots`]): an hour's take is ~340k voiced frames, and one circle
/// each every paint of the tab — every frame of a dock resize — cost
/// hundreds of ms to record.
pub fn register_batches(
    m: &VoiceMetrics,
    register: &RegisterMap,
    lo_semi: i64,
    hi_semi: i64,
    duration_ms: i64,
    size: Size,
) -> Vec<RegisterBatch> {
    let frames = m.frames;
    if frames == 0 || duration_ms <= 0 {
        return Vec::new();
    }
    let span = (hi_semi - lo_semi).clamp(1, 1 << 30) as f64;
    let (w, h) = (f64::from(size.width), f64::from(size.height));
    let mut batches = Register::ALL.map(|register| (register_color(register), Vec::new()));
    for fr in 0..frames {
        let hz = value_at(&m.f0, fr);
        let s = value_at(&register.score, fr);
        if hz.is_nan() || hz <= 0.0 || s.is_nan() {
            continue;
        }
        let midi = 69.0 + 12.0 * ((hz / 440.0).ln() / LN_2);
        // Time-based x (matches the playhead), not fr / frames — the frame
        // count is ~fft_size / hop short of len / hop, which would drift the
        // dots right.
        let x = clamp_f64(
            m.time_of_frame(fr as i64) * 1000.0 / duration_ms as f64,
            0.0,
            1.0,
        ) * w;
        let y = clamp_f64(1.0 - (midi - lo_semi as f64) / span, 0.0, 1.0) * h;
        batches[Register::of(s) as usize]
            .1
            .push(Point::new(x as f32, y as f32));
    }
    batches
        .into_iter()
        .filter(|(_, centers)| !centers.is_empty())
        .map(|(color, centers)| RegisterBatch {
            color,
            dots: merged_dots(centers, REGISTER_DOT, size.height),
        })
        .collect()
}

/// `_RegisterMapPainter`: see [`register_batches`]. Each dot is a 1.4 px
/// circle.
struct RegisterMapPainter {
    metrics: Arc<VoiceMetrics>,
    register: Arc<RegisterMap>,
    lo_semi: i64,
    hi_semi: i64,
    duration_ms: i64,
}

type RegisterKey = (Same<VoiceMetrics>, Same<RegisterMap>, i64, i64, i64);

impl<M> canvas::Program<M> for RegisterMapPainter {
    type State = KeyedCache<RegisterKey>;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        let key = (
            Same(Arc::clone(&self.metrics)),
            Same(Arc::clone(&self.register)),
            self.lo_semi,
            self.hi_semi,
            self.duration_ms,
        );
        vec![state.draw(renderer, size, key, |frame| {
            recorded();
            for batch in register_batches(
                &self.metrics,
                &self.register,
                self.lo_semi,
                self.hi_semi,
                self.duration_ms,
                size,
            ) {
                draw_dots(frame, batch.dots, REGISTER_DOT, batch.color);
            }
        })]
    }
}

/// `_TunerDialPainter`: the tuner's ±50¢ dial — a 2 px `GRID_STRONG`
/// baseline, the ±12¢ in-tune zone (`IN_TUNE`, soft), ticks every 25¢
/// (`TEXT_DISABLED`, the centre `TEXT_SECONDARY`) and the needle at
/// `cents` in its colour.
struct TunerDialPainter {
    cents: f64,
    color: Color,
}

impl<M> canvas::Program<M> for TunerDialPainter {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        let mut frame = Frame::new(renderer, size);
        let mid_y = (size.height / 2.0).round();
        let w = size.width;
        let x_of = |c: f64| ((clamp_f64(c, -50.0, 50.0) + 50.0) / 100.0) as f32 * w;
        let line =
            |frame: &mut Frame, from: Point, to: Point, color: Color, width: f32, round: bool| {
                let mut stroke = Stroke::default().with_color(color).with_width(width);
                if round {
                    stroke = stroke.with_line_cap(LineCap::Round);
                }
                frame.stroke(&Path::line(from, to), stroke);
            };
        // Baseline.
        line(
            &mut frame,
            Point::new(0.0, mid_y),
            Point::new(w, mid_y),
            Studio::GRID_STRONG,
            2.0,
            true,
        );
        // In-tune zone (±12¢).
        line(
            &mut frame,
            Point::new(x_of(-12.0), mid_y),
            Point::new(x_of(12.0), mid_y),
            theme::alpha(TUNER_GREEN, 0.40),
            4.0,
            true,
        );
        // Ticks at −50/−25/0/+25/+50.
        for c in [-50.0, -25.0, 0.0, 25.0, 50.0] {
            let x = x_of(c).round() + 0.5;
            let centre = c == 0.0;
            let h = if centre { 10.0 } else { 5.0 };
            line(
                &mut frame,
                Point::new(x, mid_y - h),
                Point::new(x, mid_y + h),
                if centre {
                    Studio::TEXT_SECONDARY
                } else {
                    Studio::TEXT_DISABLED
                },
                1.0,
                false,
            );
        }
        // Needle.
        let nx = x_of(self.cents);
        line(
            &mut frame,
            Point::new(nx, mid_y - 14.0),
            Point::new(nx, mid_y + 14.0),
            self.color,
            2.0,
            true,
        );
        frame.fill(&Path::circle(Point::new(nx, mid_y), 4.0), self.color);
        vec![frame.into_geometry()]
    }
}

/// Where the register meter's marker starts in a `width`-wide bar (it is
/// 3 px wide, centred on the score and kept inside the bar); `None` for a
/// NaN score.
pub fn register_marker_left(score: f64, width: f32) -> Option<f32> {
    if score.is_nan() {
        return None;
    }
    let x = clamp_f64(score, 0.0, 1.0) as f32 * width - 1.5;
    Some(x.max(0.0).min(width - 3.0))
}

/// The register meter's bar and marker: the bar [`METER_BAR`] tall, its
/// ends round, each register's stretch of the score in its colour; the
/// marker 3 px wide, radius 1.5, `TEXT_PRIMARY`, reaching
/// [`METER_OVERHANG`] above and below the bar.
struct RegisterMeterPainter {
    score: f64,
}

impl<M> canvas::Program<M> for RegisterMeterPainter {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        let mut frame = Frame::new(renderer, size);
        let (mix, head) = (Register::MIX_FROM as f32, Register::HEAD_FROM as f32);
        let widths = [mix, head - mix, 1.0 - head].map(|share| share * size.width);
        draw_register_bar(&mut frame, METER_OVERHANG, METER_BAR, widths);
        if let Some(left) = register_marker_left(self.score, size.width) {
            frame.fill(
                &Path::rounded_rectangle(
                    Point::new(left, 0.0),
                    Size::new(3.0, METER_BAR + 2.0 * METER_OVERHANG),
                    Radius::from(1.5),
                ),
                Studio::TEXT_PRIMARY,
            );
        }
        vec![frame.into_geometry()]
    }
}
