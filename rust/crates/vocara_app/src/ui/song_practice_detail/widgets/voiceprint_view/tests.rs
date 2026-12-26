//! The voiceprint tabs' tests:
//!
//! - `voiceprint_tabs_test.dart`'s rendering cases — every tab against the
//!   analysis the REAL DSP produces from degenerate audio (no voiced frame,
//!   one frame, an all-NaN F0, a single spectrogram column: the inputs that
//!   divide by frames - 1, index [0] or normalise by a range of zero), and
//!   against a live monitor fed what a misbehaving driver could deliver.
//!   Range and Dynamics, which that test also rendered, are
//!   `voice_profile_view`'s; the monitor's own assertions are ported with
//!   `monitor_service`.
//! - The voiceprint parts of `analysis_frame_timing_test.dart` (the dock
//!   spectrogram's seek and the readouts under the playhead; its image and
//!   overlay placement are `spectrogram_painter`'s tests) and of
//!   `playhead_repaint_test.dart` (a playhead or screen tick leaves the
//!   tabs' still layers alone; the rest of that file needs the detail
//!   screen).
//!
//! A tab "renders" when the headless renderer draws it: layout, every canvas
//! and every text, without a panic (Flutter's `takeException`).

use std::f64::consts::PI;
use std::panic::{catch_unwind, AssertUnwindSafe};

use iced::advanced::renderer::Headless;
use iced::{Font, Settings};
use iced_test::runtime::user_interface::{self, UserInterface};
use iced_test::selector::Candidate;
use iced_test::Simulator;
use vocara_model::models::audio_track::AudioTrackKind;
use vocara_model::models::voice_metrics::{
    analyze_register, analyze_voice_profile, compute_ltas, VoiceProfile, VoiceProfileOptions,
};
use vocara_model::util::dart_date_time::DateTime;
use vocara_services::audio_dsp::{compute_spectrogram, compute_voice_metrics, AnalysisParams};

use super::*;
use crate::ui::core::theme::app_theme;
use crate::ui::core::widgets::spectrogram_painter::spectrogram_image_rect;
use crate::ui::song_practice_detail::widgets::left_panel::summary_cells;
use crate::ui::song_practice_detail::widgets::live_spectrogram::tests::{fed, sine};

const SR: i64 = 48000;
const HOP: i64 = 512;
const FFT: i64 = 2048;

// ------------------------------------------------------------ the source

/// The test's [`AnalysisSource`] (`_Source`).
#[derive(Default)]
struct Source {
    track: Option<Arc<AudioTrack>>,
    metrics: Option<Arc<VoiceMetrics>>,
    spectrogram: Option<Arc<Spectrogram>>,
    profile: Option<Arc<VoiceProfile>>,
    ltas: Option<Arc<Ltas>>,
    register: Option<Arc<RegisterMap>>,
    loading: bool,
    /// The metrics half's flag; `loading` when unset.
    metrics_loading: Option<bool>,
    duration_ms: i64,
    /// Set for a live source, which also supplies the monitor.
    monitor: Option<Arc<MonitorService>>,
    position: Duration,
    revision: u64,
}

impl AnalysisSource for Source {
    fn selected_track(&self) -> Option<Arc<AudioTrack>> {
        self.track.clone()
    }
    fn analysis_start_ms(&self) -> i64 {
        0
    }
    fn analysis_duration_ms(&self) -> i64 {
        self.duration_ms
    }
    fn selected_metrics(&self) -> Option<Arc<VoiceMetrics>> {
        self.metrics.clone()
    }
    fn selected_spectrogram(&self) -> Option<Arc<Spectrogram>> {
        self.spectrogram.clone()
    }
    fn selected_profile(&self) -> Option<Arc<VoiceProfile>> {
        self.profile.clone()
    }
    fn selected_ltas(&self) -> Option<Arc<Ltas>> {
        self.ltas.clone()
    }
    fn selected_register(&self) -> Option<Arc<RegisterMap>> {
        self.register.clone()
    }
    fn spectrogram_loading(&self) -> bool {
        self.loading
    }
    fn metrics_loading(&self) -> bool {
        self.metrics_loading.unwrap_or(self.loading)
    }
    fn live_monitor(&self) -> bool {
        self.monitor.is_some()
    }
    fn monitor(&self) -> &MonitorService {
        self.monitor
            .as_deref()
            .expect("a non-live source must never reach the monitor")
    }
    fn position(&self) -> Duration {
        self.position
    }
    fn revision(&self) -> u64 {
        self.revision
    }
}

fn track(duration_ms: i64) -> Arc<AudioTrack> {
    Arc::new(
        AudioTrack::new(
            "t1",
            AudioTrackKind::Vocal,
            "Take 1",
            DateTime::utc_ymd(2026, 1, 1),
        )
        .with_audio("/x.wav", 0, duration_ms, Vec::new()),
    )
}

/// A source carrying the analysis the real DSP produces for `samples`.
fn analyzed(samples: &[f32]) -> Source {
    let params = AnalysisParams::default();
    let metrics = Arc::new(compute_voice_metrics(samples, SR, params));
    let spec = Arc::new(compute_spectrogram(samples, SR, params));
    let ms = round_to_i64(samples.len() as f64 / SR as f64 * 1000.0);
    Source {
        track: Some(track(ms)),
        profile: Some(Arc::new(analyze_voice_profile(
            &metrics,
            VoiceProfileOptions::default(),
        ))),
        ltas: Some(Arc::new(compute_ltas(&spec, Some(&metrics)))),
        register: Some(Arc::new(analyze_register(
            &metrics,
            RegisterOptions::default(),
        ))),
        metrics: Some(metrics),
        spectrogram: Some(spec),
        duration_ms: ms,
        ..Source::default()
    }
}

/// A live source whose monitor has been fed `samples` from the mic.
fn live(samples: &[f32]) -> Source {
    Source {
        monitor: Some(Arc::new(fed(samples))),
        ..Source::default()
    }
}

// ------------------------------------------------------------- the tabs

type Tab = for<'a> fn(&'a dyn AnalysisSource, &'a VoiceprintState) -> Element<'a, Message>;

fn spectrogram<'a>(s: &'a dyn AnalysisSource, state: &'a VoiceprintState) -> Element<'a, Message> {
    spectrogram_tab(s, state)
}
fn power<'a>(s: &'a dyn AnalysisSource, _: &'a VoiceprintState) -> Element<'a, Message> {
    power_tab(s)
}
fn vowel<'a>(s: &'a dyn AnalysisSource, _: &'a VoiceprintState) -> Element<'a, Message> {
    vowel_tab(s)
}
fn pitch<'a>(s: &'a dyn AnalysisSource, _: &'a VoiceprintState) -> Element<'a, Message> {
    pitch_tab(s)
}
fn timbre<'a>(s: &'a dyn AnalysisSource, _: &'a VoiceprintState) -> Element<'a, Message> {
    timbre_tab(s)
}
fn ltas<'a>(s: &'a dyn AnalysisSource, _: &'a VoiceprintState) -> Element<'a, Message> {
    ltas_tab(s)
}
fn vibrato<'a>(s: &'a dyn AnalysisSource, _: &'a VoiceprintState) -> Element<'a, Message> {
    vibrato_tab(s)
}
fn register<'a>(s: &'a dyn AnalysisSource, _: &'a VoiceprintState) -> Element<'a, Message> {
    register_tab(s)
}

const TABS: [(&str, Tab); 8] = [
    ("Spectrogram", spectrogram),
    ("Power", power),
    ("Vowel", vowel),
    ("Pitch", pitch),
    ("Timbre", timbre),
    ("LTAS", ltas),
    ("Vibrato", vibrato),
    ("Register", register),
];

/// The dock is a wide, short strip: a realistic one, so the tabs lay out the
/// way they ship.
const DOCK: Size = Size {
    width: 1440.0,
    height: 260.0,
};

/// The host's image state for `src`, its render landed (as the dock's task
/// would land it).
fn synced(src: &dyn AnalysisSource) -> VoiceprintState {
    let mut state = VoiceprintState::new();
    if let Some(request) = state.sync_request(src) {
        state.rendered(request.run());
    }
    state
}

fn simulator<'a>(
    tab: Tab,
    src: &'a dyn AnalysisSource,
    state: &'a VoiceprintState,
    size: Size,
) -> Simulator<'a, Message> {
    Simulator::with_size(Settings::default(), size, tab(src, state))
}

/// Every tab, one at a time: a tab that panics must not be masked by a
/// sibling, and the failure names which one.
fn pump_tabs(src: &Source) {
    let state = synced(src);
    for (name, tab) in TABS {
        let drawn = catch_unwind(AssertUnwindSafe(|| {
            let mut ui = simulator(tab, src, &state, DOCK);
            ui.snapshot(&app_theme()).expect("snapshot");
        }));
        assert!(drawn.is_ok(), "the {name} tab panicked");
    }
}

/// Every text on screen.
fn texts(ui: &mut Simulator<'_, Message>) -> Vec<String> {
    let mut found = Vec::new();
    let _ = ui.find(|candidate: Candidate<'_>| {
        if let Candidate::Text { content, .. } = candidate {
            found.push(content.to_string());
        }
        None::<()>
    });
    found
}

// ----------------------------------------------- voiceprint_tabs_test

// One circle per voiced frame (a paint and a colour lerp each) was ~56k
// calls per paint of a 10-minute take, on every frame of a dock resize.
#[test]
fn the_register_map_draws_its_dots_in_batches_not_one_by_one() {
    let src = analyzed(&sine(48000, 220.0, SR as f64));
    let m = src.metrics.clone().unwrap();
    let reg = src.register.clone().unwrap();
    let voiced = (0..m.frames)
        .filter(|&fr| m.f0[fr] > 0.0 && !reg.score[fr].is_nan())
        .count();
    assert!(voiced > 50, "the take must have voiced frames");
    let range = pitch_range_of(&m);
    let batches = register_batches(
        &m,
        &reg,
        range.lo,
        range.hi,
        src.duration_ms,
        Size::new(1358.0, 200.0),
    );
    assert!(!batches.is_empty());
    assert!(batches.len() <= Register::ALL.len(), "one per register");
    let dots: usize = batches.iter().map(|b| b.dots.len()).sum();
    assert_eq!(dots, voiced, "every voiced frame, once");
    // Chest to head.
    for pair in batches.windows(2) {
        assert!(pair[0].color.r >= pair[1].color.r);
    }
    let state = VoiceprintState::new();
    simulator(register, &src, &state, DOCK)
        .snapshot(&app_theme())
        .expect("the register tab draws");
}

/// A 1 s take of A3 whose H1−H2 gives the register `score` says at each
/// frame.
fn scored(score: impl Fn(usize) -> f64) -> Source {
    let mut src = analyzed(&sine(48000, 220.0, SR as f64));
    let RegisterOptions {
        center_db,
        scale_db,
    } = RegisterOptions::default();
    let mut m = (**src.metrics.as_ref().unwrap()).clone();
    for (i, h1h2) in m.h1h2.iter_mut().enumerate() {
        let s = score(i);
        *h1h2 = (center_db + scale_db * (s / (1.0 - s)).ln()) as f32;
    }
    src.register = Some(Arc::new(analyze_register(&m, RegisterOptions::default())));
    src.metrics = Some(Arc::new(m));
    src
}

// The curve ran along a gradient of the score, the legend and its shares went
// by the three registers: a take whose legend read "Head 100%" was drawn in
// all but mix's colour.
#[test]
fn the_register_curve_the_legend_and_the_shares_agree() {
    use crate::ui::core::widgets::animated::testing::{near, Frames};
    let all_of = |src: &Source| {
        let (m, reg) = (src.metrics.clone().unwrap(), src.register.clone().unwrap());
        let range = pitch_range_of(&m);
        let size = Size::new(1358.0, 200.0);
        let batches = register_batches(&m, &reg, range.lo, range.hi, src.duration_ms, size);
        let share =
            |b: &RegisterBatch| b.dots.len() as f64 * 100.0 / reg.voiced_frames.max(1) as f64;
        batches
            .iter()
            .map(|b| (b.color, share(b).round()))
            .collect::<Vec<_>>()
    };
    let [chest, mix, head] = Register::ALL.map(register_color);

    let src = scored(|_| 0.62);
    assert_eq!(all_of(&src), [(head, 100.0)]);
    let state = VoiceprintState::new();
    let shown = texts(&mut simulator(register, &src, &state, DOCK));
    for share in ["Chest 0%", "Mix 0%", "Head 100%"] {
        assert!(shown.iter().any(|t| t == share), "{shown:?}");
    }
    let mut window = Frames::new(DOCK);
    window.frame(register(&src, &state), &[], iced::time::Instant::now());
    // Below the header, and the legend in it.
    let drawn = |color: Color| {
        (60..DOCK.height as u32).any(|y| {
            (0..DOCK.width as u32)
                .any(|x| near(window.pixel(Point::new(x as f32, y as f32)), color))
        })
    };
    assert!(drawn(head) && !drawn(mix) && !drawn(chest));

    // Scores on either side of each step.
    let src = scored(|i| [0.05, 0.39, 0.41, 0.59, 0.61][i % 5]);
    let reg = src.register.clone().unwrap();
    assert_eq!(
        all_of(&src),
        [
            (chest, reg.chest_pct.round()),
            (mix, reg.mix_pct.round()),
            (head, reg.head_pct.round()),
        ]
    );
    // Whole percents that add up: each rounded by itself, the legend read
    // 41, 40 and 20.
    let shown = texts(&mut simulator(register, &src, &state, DOCK));
    for share in ["Chest 41%", "Mix 39%", "Head 20%"] {
        assert!(shown.iter().any(|t| t == share), "{shown:?}");
    }
    assert!(reg.chest_pct > 30.0 && reg.mix_pct > 30.0 && reg.head_pct > 10.0);
}

#[test]
fn every_tab_renders_a_normal_take() {
    pump_tabs(&analyzed(&sine(48000, 220.0, SR as f64)));
}

#[test]
fn every_tab_renders_a_silent_take() {
    // The muted-input case: metrics exist, but nothing is voiced, so every
    // per-frame curve is empty of usable values and the aggregates are NaN.
    let src = analyzed(&[0.0; 48000]);
    assert!(src.metrics.as_ref().unwrap().frames > 0);
    pump_tabs(&src);
}

#[test]
fn every_tab_renders_a_take_stopped_after_one_buffer() {
    pump_tabs(&analyzed(&sine(256, 220.0, SR as f64)));
}

#[test]
fn every_tab_renders_a_single_sample_take() {
    pump_tabs(&analyzed(&sine(1, 220.0, SR as f64)));
}

#[test]
fn every_tab_renders_a_dc_take() {
    pump_tabs(&analyzed(&[1.0; 48000]));
}

#[test]
fn every_tab_renders_audio_carrying_non_finite_samples() {
    let mut data = sine(48000, 220.0, SR as f64);
    data[100] = f32::NAN;
    data[200] = f32::INFINITY;
    data[300] = f32::NEG_INFINITY;
    pump_tabs(&analyzed(&data));
}

#[test]
fn every_tab_renders_with_nothing_selected() {
    let src = Source::default();
    pump_tabs(&src);
    let state = VoiceprintState::new();
    for (name, tab) in TABS {
        let mut ui = simulator(tab, &src, &state, DOCK);
        assert!(ui.find(SELECT_TAKE_HINT).is_ok(), "{name}");
    }
}

#[test]
fn a_backing_track_is_not_analyzed() {
    let mut backing = AudioTrack::clone(&track(1000));
    backing.kind = AudioTrackKind::Accompaniment;
    let src = Source {
        track: Some(Arc::new(backing)),
        ..analyzed(&sine(4800, 220.0, SR as f64))
    };
    let state = synced(&src);
    // One message on every tab, with the Live hint where the tab shows the
    // mic (all of these do).
    for (name, tab) in TABS {
        let mut ui = simulator(tab, &src, &state, DOCK);
        assert!(ui.find(backing_selected(true)).is_ok(), "{name}");
    }
}

#[test]
fn every_tab_renders_while_the_analysis_is_still_computing() {
    pump_tabs(&Source {
        track: Some(track(1000)),
        loading: true,
        duration_ms: 1000,
        ..Source::default()
    });
}

#[test]
fn a_take_without_analysis_says_what_can_be_analyzed() {
    let src = Source {
        track: Some(track(1000)),
        duration_ms: 1000,
        ..Source::default()
    };
    let state = VoiceprintState::new();
    let said = format!("{NO_ANALYSIS_HINT}\n{LIVE_HINT}");
    for (name, tab) in TABS {
        let mut ui = simulator(tab, &src, &state, DOCK);
        assert!(ui.find(said.as_str()).is_ok(), "{name}");
    }
}

// An empty take read "Analysis is available for recorded takes (WAV)." on
// some tabs, with the Live hint on others; every tab now says it has no
// audio, as its lanes do, and that it shows the mic too.
#[test]
fn an_empty_take_says_it_has_no_audio_yet_on_every_tab() {
    let empty = Arc::new(AudioTrack::new(
        "t1",
        AudioTrackKind::Vocal,
        "Take 2",
        DateTime::utc_ymd(2026, 1, 1),
    ));
    let src = Source {
        track: Some(empty),
        ..Source::default()
    };
    let state = VoiceprintState::new();
    let said = "No audio in this take yet.\nSwitch to Live to watch your voice as you sing.";
    for (name, tab) in TABS {
        let mut ui = simulator(tab, &src, &state, DOCK);
        assert!(ui.find(said).is_ok(), "{name}");
    }
}

#[test]
fn each_tab_waits_only_on_the_half_of_the_analysis_it_reads() {
    // The halves compute apart (the byte budget drops one, a folded-out lane
    // asks for its own): one flag for both hid a held spectrogram behind a
    // spinner, and split the wrong way the metric tabs said a take still
    // computing could not be analyzed.
    let whole = analyzed(&sine(48000, 220.0, SR as f64));
    let reads_spectrogram_only = ["Spectrogram", "Power"];
    let spins = |tab: Tab, src: &Source| {
        let state = synced(src);
        let mut ui = simulator(tab, src, &state, DOCK);
        ui.snapshot(&app_theme()).expect("draws");
        ui.find(ANALYZING_HINT).is_ok()
    };
    let metrics_computing = Source {
        track: whole.track.clone(),
        spectrogram: whole.spectrogram.clone(),
        metrics_loading: Some(true),
        duration_ms: whole.duration_ms,
        ..Source::default()
    };
    let spectrogram_computing = Source {
        track: whole.track.clone(),
        metrics: whole.metrics.clone(),
        profile: whole.profile.clone(),
        register: whole.register.clone(),
        loading: true,
        metrics_loading: Some(false),
        duration_ms: whole.duration_ms,
        ..Source::default()
    };
    for (name, tab) in TABS {
        let spectral = reads_spectrogram_only.contains(&name);
        assert_eq!(
            spins(tab, &metrics_computing),
            !spectral,
            "{name}, spectrogram held, metrics computing"
        );
        if name == "LTAS" {
            continue; // reads both halves
        }
        assert_eq!(
            spins(tab, &spectrogram_computing),
            spectral,
            "{name}, metrics held, spectrogram computing"
        );
    }
}

#[test]
fn outside_the_take_the_readouts_are_empty_not_its_edge_frame() {
    // The playhead was clamped into the subject's span, so past the take's
    // end the metrics bar (and the spectrum, vowel and vibrato readouts)
    // kept showing its LAST frame as if it were playing.
    let mut src = analyzed(&sine(24000, 220.0, SR as f64)); // 0.5 s, voiced
    let state = VoiceprintState::new();
    src.position = Duration::from_millis(250);
    let shown = texts(&mut simulator(timbre, &src, &state, DOCK));
    assert!(
        shown.iter().any(|t| t.contains("Hz")),
        "over the take: {shown:?}"
    );

    src.position = Duration::from_secs(3);
    let shown = texts(&mut simulator(timbre, &src, &state, DOCK));
    let hz_readout = |t: &String| {
        t.strip_suffix(" Hz")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    assert!(!shown.iter().any(hz_readout), "{shown:?}");
    // The other readouts under the playhead read nothing there either.
    let m = src.metrics.clone().unwrap();
    let spec = src.spectrogram.clone().unwrap();
    let (column, formants) = power_readout(src.position, src.duration_ms, 0, &spec, Some(&m));
    assert!(column.is_empty() && formants.is_empty());
    let (f1, f2) = vowel_formants(src.position, src.duration_ms, 0, &m);
    assert!(f1.is_nan() && f2.is_nan());
    assert!(playhead_vibrato(src.position, src.duration_ms, 0, &m).is_none());
    // Over the take they read its frame.
    let at = Duration::from_millis(250);
    let (column, formants) = power_readout(at, src.duration_ms, 0, &spec, Some(&m));
    assert_eq!(column.len(), spec.bins);
    assert_eq!(formants.len(), 3);
}

#[test]
fn a_subject_with_a_zero_length_span_does_not_divide_by_it() {
    // The views map the playhead onto the subject by dividing by its span.
    let base = analyzed(&sine(4800, 220.0, SR as f64));
    pump_tabs(&Source {
        track: Some(track(0)),
        duration_ms: 0,
        ..base
    });
}

#[test]
fn the_ltas_stats_read_a_dash_rather_than_fail_on_a_non_finite_value() {
    // Dart's int.round() threw on NaN / Infinity, which replaced the whole
    // tab with an error widget; a stat that cannot be measured reads as a
    // dash, like the rest of the dock's readouts.
    let base = analyzed(&sine(48000, 220.0, SR as f64));
    let l = Ltas::clone(base.ltas.as_ref().unwrap());
    let src = Source {
        ltas: Some(Arc::new(Ltas {
            alpha_ratio: f64::NAN,
            singers_formant_db: f64::INFINITY,
            ..l
        })),
        ..base
    };
    let state = synced(&src);
    let mut ui = simulator(ltas, &src, &state, DOCK);
    ui.snapshot(&app_theme()).expect("draws");
    let dashes = texts(&mut ui).iter().filter(|t| *t == "—").count();
    assert_eq!(dashes, 2);
}

// The LTAS tab's stats (−30 to 0 dB, so nearly always negative) read
// "Brightness α  -14 dB" beside the Timbre tab's "−10.0 dB": the number's
// shown minus was set, the reading it is labelled by kept the hyphen.
#[test]
fn the_ltas_stats_read_with_a_true_minus() {
    let base = analyzed(&sine(48000, 220.0, SR as f64));
    let l = Ltas::clone(base.ltas.as_ref().unwrap());
    let src = Source {
        ltas: Some(Arc::new(Ltas {
            alpha_ratio: -14.2,
            singers_formant_db: -21.6,
            ..l
        })),
        ..base
    };
    let state = synced(&src);
    let shown = texts(&mut simulator(ltas, &src, &state, DOCK));
    for want in ["\u{2212}14 dB", "\u{2212}14", "\u{2212}22 dB", "\u{2212}22"] {
        assert!(shown.iter().any(|t| t == want), "{want}: {shown:?}");
    }
    assert!(!shown.iter().any(|t| t.starts_with('-')), "{shown:?}");
}

// The Timbre tab's Ring tip called it the "singer's-formant ring" beside
// an LTAS readout and a Summary card named the Singer's formant, which read
// another number for the same take: one measure, it seemed, with two
// values. Each tip says what it weighs and where, and that the other weighs
// the same ring another way.
#[test]
fn ring_and_the_singers_formant_say_what_each_weighs_and_how_they_differ() {
    use crate::ui::core::widgets::material_tooltip::testing::tip_fades_in;
    assert!(RING_TIP.starts_with("Ring: "), "{RING_TIP}");
    assert!(!RING_TIP.contains("formant ring"), "{RING_TIP}");
    for words in [
        "2\u{2013}4 kHz",
        "below 2 kHz",
        "moment by moment",
        "Singer\u{2019}s formant",
        "average spectrum",
    ] {
        assert!(RING_TIP.contains(words), "{words} in {RING_TIP}");
    }
    assert!(
        SINGERS_FORMANT_TIP.starts_with("Singer\u{2019}s formant: "),
        "{SINGERS_FORMANT_TIP}"
    );
    for words in [
        "2.6\u{2013}3.8 kHz",
        "below 2 kHz",
        "average spectrum",
        "Ring, in Timbre",
        "moment by moment",
    ] {
        assert!(
            SINGERS_FORMANT_TIP.contains(words),
            "{words} in {SINGERS_FORMANT_TIP}"
        );
    }
    // The take's Ring readout reads it, where it reads "—" after.
    assert!(take_timbre_tip(RING_TIP).starts_with(RING_TIP));
    assert!(!take_timbre_tip(RING_TIP).contains(".."));

    // Each called the other's band "the same ring", though Ring's is 2–4
    // kHz and the Singer's formant's 2.6–3.8 (`metrics.rs`'s `b2k`/`b4k`,
    // `voice_metrics.rs`'s `finalize_ltas`): each names the other's band,
    // and ends as the app's sentence tips do.
    for tip in [RING_TIP, SINGERS_FORMANT_TIP] {
        assert!(!tip.contains("the same ring"), "{tip}");
        assert!(tip.ends_with('.'), "{tip}");
        for band in ["2\u{2013}4 kHz", "2.6\u{2013}3.8 kHz"] {
            assert!(tip.contains(band), "{band} in {tip}");
        }
    }

    // The LTAS tab's readout has its tip (the legend, in the header, names
    // the band the same).
    let src = analyzed(&sine(48000, 220.0, SR as f64));
    let state = synced(&src);
    let mut ui = simulator(ltas, &src, &state, DOCK);
    let mut labels = Vec::new();
    let _ = ui.find(|candidate: Candidate<'_>| {
        if let Candidate::Text {
            content, bounds, ..
        } = candidate
        {
            if content == "Singer\u{2019}s formant" {
                labels.push(bounds);
            }
        }
        None::<()>
    });
    let label = labels
        .into_iter()
        .find(|bounds| bounds.y > 30.0)
        .expect("the readout, under the header");
    assert!(tip_fades_in(DOCK, label.center(), || ltas(&src, &state)));
}

#[test]
fn the_ltas_tab_names_its_average_and_its_stats() {
    let src = analyzed(&sine(48000, 220.0, SR as f64));
    let state = synced(&src);
    let shown = texts(&mut simulator(ltas, &src, &state, DOCK));
    assert!(
        shown.iter().any(|t| t == "LTAS · average spectrum"),
        "{shown:?}"
    );
    assert!(shown.iter().any(|t| t == "Singer\u{2019}s formant"));
    assert!(shown.iter().any(|t| t.ends_with(" dB")));
}

// -------------------------------------------------- the LIVE monitor path

// The views the mic drives: a rolling spectrogram, the tuner, the live
// spectrum strip, the live LTAS, vibrato and register panels.
// MonitorService::feed_samples takes raw mic samples straight from the
// input driver, so these feed it what a misbehaving driver could deliver.

#[test]
fn live_renders_a_fed_monitor() {
    let src = live(&sine(24000, 220.0, SR as f64));
    pump_tabs(&src);
    let state = VoiceprintState::new();
    let shown = texts(&mut simulator(spectrogram, &src, &state, DOCK));
    assert!(shown.iter().any(|t| t == "Live"), "{shown:?}");
    assert!(!shown
        .iter()
        .any(|t| t
            == crate::ui::song_practice_detail::widgets::live_spectrogram::LIVE_SPECTROGRAM_HINT));
}

#[test]
fn live_renders_a_monitor_fed_silence() {
    let src = live(&[0.0; 24000]);
    pump_tabs(&src);
    let state = VoiceprintState::new();
    assert!(simulator(ltas, &src, &state, DOCK)
        .find("Sing into the mic to build your live average spectrum.")
        .is_ok());
    assert!(simulator(register, &src, &state, DOCK)
        .find("Sing into the mic to map your registers live.")
        .is_ok());
    assert!(simulator(pitch, &src, &state, DOCK)
        .find(PITCH_LIVE_HINT)
        .is_ok());
}

// Two of them trailed off ("Sing to see your voiceprint…"), as what is being
// worked on does, and spoke of what no tab is called.
#[test]
fn every_live_tab_asks_for_a_voice_in_one_voice() {
    let src = live(&[]);
    let state = VoiceprintState::new();
    for (name, tab) in TABS {
        let shown = texts(&mut simulator(tab, &src, &state, DOCK));
        // Vowel shows its reference vowels from the start.
        let Some(asks) = shown.iter().find(|t| t.starts_with("Sing ")) else {
            assert_eq!(name, "Vowel");
            continue;
        };
        let ask = ["Sing into the mic to ", "Sing and hold a note to "];
        assert!(ask.iter().any(|a| asks.starts_with(a)), "{name}: {asks}");
        assert!(asks.ends_with('.'), "{name}: {asks}");
    }
}

#[test]
fn live_renders_a_monitor_fed_non_finite_samples() {
    let mut data = sine(24000, 220.0, SR as f64);
    data[100] = f32::NAN;
    data[200] = f32::INFINITY;
    data[300] = f32::NEG_INFINITY;
    pump_tabs(&live(&data));
}

#[test]
fn live_a_nan_inside_a_sustained_note_leaves_the_tabs_drawable() {
    // The frame carrying the NaN still counts as voiced (the gate rides
    // through a few unvoiced frames), so it reaches the running sums; the
    // monitor scrubs it (its own test), and the LTAS tab formats the result.
    let mut data = sine(48000, 220.0, SR as f64);
    data[30000] = f32::NAN;
    let src = live(&data);
    {
        let m = src.monitor().read();
        let ltas = m.live_ltas().expect("a held note accumulates an LTAS");
        assert!(ltas.alpha_ratio.is_finite());
        assert!(ltas.singers_formant_db.is_finite());
        assert!(m.tilt_avg().is_finite() && m.cpp_avg().is_finite());
    }
    pump_tabs(&src);
    let state = VoiceprintState::new();
    let shown = texts(&mut simulator(ltas, &src, &state, DOCK));
    assert!(
        shown.iter().any(|t| t == "LTAS · running average"),
        "{shown:?}"
    );
}

#[test]
fn live_renders_a_monitor_started_but_never_fed() {
    let monitor = MonitorService::default();
    monitor.start();
    pump_tabs(&Source {
        monitor: Some(Arc::new(monitor)),
        ..Source::default()
    });
}

#[test]
fn every_live_tab_waits_titled_with_its_badge_and_a_word() {
    // Power waited on an empty plot with no word and no Live badge; LTAS
    // and Register on a bare hint with no title. Pitch, Timbre and Vowel
    // show their title and badge.
    let monitor = MonitorService::default();
    monitor.start();
    let src = Source {
        monitor: Some(Arc::new(monitor)),
        ..Source::default()
    };
    let state = VoiceprintState::new();
    for (tab, title, hint) in [
        (power as Tab, "Power spectrum", Some(POWER_LIVE_HINT)),
        (ltas as Tab, "LTAS · running average", Some(LTAS_LIVE_HINT)),
        (register as Tab, "Register", Some(REGISTER_LIVE_HINT)),
        (pitch as Tab, "Tuner", None),
        // Its numbers are the mic's: it said only that its curves were
        // for recorded takes, where an empty take sent the singer to Live.
        (timbre as Tab, "Timbre", Some(TIMBRE_LIVE_HINT)),
        (vowel as Tab, "Vowel space · F1 × F2", None),
        // Waiting, not "None / straight tone" before a note was heard.
        (vibrato as Tab, "Vibrato", Some("no note yet")),
    ] {
        let shown = texts(&mut simulator(tab, &src, &state, DOCK));
        for label in [Some(title), Some("Live"), hint].into_iter().flatten() {
            assert!(
                shown.iter().any(|t| t == label),
                "{title}: {label} in {shown:?}"
            );
        }
        assert!(!shown.iter().any(|t| t == "straight tone"), "{title}");
    }
}

#[test]
fn the_live_power_and_ltas_hints_line_up_with_their_titles() {
    // The title stood in from the tab's edge for the dB axis, the hint's
    // well did not: on Take the plot lines up with the title.
    let monitor = MonitorService::default();
    monitor.start();
    let src = Source {
        monitor: Some(Arc::new(monitor)),
        ..Source::default()
    };
    let state = VoiceprintState::new();
    let right = DOCK.width - TAB_PADDING.right;
    for (tab, title, hint) in [
        (power as Tab, "Power spectrum", POWER_LIVE_HINT),
        (ltas as Tab, "LTAS · running average", LTAS_LIVE_HINT),
    ] {
        let mut ui = simulator(tab, &src, &state, DOCK);
        let title = ui.find(title).expect("the title").bounds();
        let hint = ui.find(hint).expect("the hint").bounds();
        assert_eq!(title.x, TAB_PADDING.left + AXIS_WIDTH);
        // Centred in a well from the title's left to the tab's right.
        assert!(
            (hint.center_x() - (title.x + right) / 2.0).abs() < 1.0,
            "{title:?} {hint:?}"
        );
    }
}

#[test]
fn a_held_live_note_tunes_and_maps_its_register() {
    let src = live(&sine(48000, 220.0, SR as f64));
    let state = VoiceprintState::new();
    // 220 Hz is A3, in tune.
    let shown = texts(&mut simulator(pitch, &src, &state, DOCK));
    assert!(shown.iter().any(|t| t == "A3"), "{shown:?}");
    let shown = texts(&mut simulator(register, &src, &state, DOCK));
    assert!(
        shown
            .iter()
            .any(|t| t.starts_with("Chest ") && t.ends_with('%')),
        "{shown:?}"
    );
}

// Every readout's negative numbers take a true minus: the live H1−H2 line
// read "H1−H2  -14.0 dB", a hyphen after the label's minus.
#[test]
fn a_pressed_live_note_reads_its_h1h2_with_a_true_minus() {
    // A weak fundamental under a strong second harmonic: H1 below H2.
    let n = 48000;
    let samples: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f64 / SR as f64;
            let w = 2.0 * std::f64::consts::PI * 220.0 * t;
            (0.1 * w.sin() + 0.5 * (2.0 * w).sin()) as f32
        })
        .collect();
    let src = live(&samples);
    let state = VoiceprintState::new();
    let shown = texts(&mut simulator(register, &src, &state, DOCK));
    let line = shown
        .iter()
        .find(|t| t.starts_with("H1−H2  "))
        .unwrap_or_else(|| panic!("the H1−H2 line: {shown:?}"));
    assert!(line.starts_with("H1−H2  \u{2212}"), "{line:?}");
    assert!(!line.contains('-'), "{line:?}");
}

// ---------------------------------------- analysis_frame_timing_test

/// Silence, then a steady 220 Hz tone from exactly 500 ms; 1200 ms long.
fn burst() -> Vec<f32> {
    let n = (1200 * SR / 1000) as usize;
    let onset = (500 * SR / 1000) as usize;
    (0..n)
        .map(|i| {
            if i < onset {
                0.0
            } else {
                (0.3 * (2.0 * PI * 220.0 * (i - onset) as f64 / SR as f64).sin()) as f32
            }
        })
        .collect()
}

/// The window-centre time of frame `f` for the production framing, spelled
/// out rather than read back through the mapping under test.
fn centre_seconds(f: i64) -> f64 {
    (f * HOP + FFT / 2) as f64 / SR as f64
}

/// Where the take stack sits in a dock tab: past the tab's padding and the
/// frequency axis, to the tab's right padding.
const STACK_LEFT: f32 = TAB_PADDING.left + AXIS_WIDTH;

fn stack_width(window: Size) -> f32 {
    window.width - STACK_LEFT - TAB_PADDING.right
}

#[test]
fn a_tap_on_a_column_seeks_to_its_frame_and_the_readouts_read_it() {
    let samples = burst();
    let params = AnalysisParams::default();
    let m = Arc::new(compute_voice_metrics(&samples, SR, params));
    let spec = Arc::new(compute_spectrogram(&samples, SR, params));
    let src = Source {
        track: Some(track(1200)),
        metrics: Some(Arc::clone(&m)),
        spectrogram: Some(Arc::clone(&spec)),
        duration_ms: 1200,
        ..Source::default()
    };
    let window = Size::new(1440.0, 300.0);
    let state = synced(&src);
    // The image's column 45 on the stack's axis.
    let w = stack_width(window);
    let dst = spectrogram_image_rect(spec.as_ref(), 1200, Size::new(w, 200.0)).unwrap();
    let col_w = dst.width / spec.frames as f32;
    let x = dst.x + (45.0 + 0.5) * col_w;

    let mut ui = simulator(spectrogram, &src, &state, window);
    ui.point_at(Point::new(STACK_LEFT + x, 150.0));
    ui.simulate(iced_test::simulator::click());
    let seeks: Vec<Duration> = ui
        .into_messages()
        .filter_map(|m| match m {
            Message::Seek(at) => Some(at),
            _ => None,
        })
        .collect();
    assert_eq!(seeks.len(), 1, "the press seeks once; the release does not");
    let at = seeks[0].as_millis() as f64 / 1000.0;
    assert!((at - spec.time_of_frame(45)).abs() < 0.001, "{at}");
    assert_eq!(spec.frame_at_time(at), 45);
    assert_eq!(m.frame_at_time(at), 45);
    assert!((spec.time_of_frame(45) - centre_seconds(45)).abs() < 1e-12);
}

#[test]
fn a_drag_on_the_spectrogram_seeks_along_with_the_pointer() {
    let src = analyzed(&sine(48000, 220.0, SR as f64));
    let window = Size::new(1440.0, 300.0);
    let state = synced(&src);
    let w = stack_width(window);
    let mut ui = simulator(spectrogram, &src, &state, window);
    let at = |x: f32| Point::new(STACK_LEFT + x, 150.0);
    let moved = |p: Point| iced::Event::Mouse(mouse::Event::CursorMoved { position: p });
    ui.point_at(at(w / 4.0));
    ui.simulate([iced::Event::Mouse(mouse::Event::ButtonPressed(
        mouse::Button::Left,
    ))]);
    // Still a click, which wobbles.
    ui.point_at(at(w / 4.0 + 3.0));
    ui.simulate([moved(at(w / 4.0 + 3.0))]);
    ui.point_at(at(w / 2.0));
    ui.simulate([moved(at(w / 2.0))]);
    // Past the panel's right edge: clamped to the subject's end.
    ui.point_at(at(w + 300.0));
    ui.simulate([moved(at(w + 300.0))]);
    ui.simulate([iced::Event::Mouse(mouse::Event::ButtonReleased(
        mouse::Button::Left,
    ))]);
    // A move after the release seeks nothing.
    ui.point_at(at(10.0));
    ui.simulate([moved(at(10.0))]);
    let seeks: Vec<i64> = ui
        .into_messages()
        .filter_map(|m| match m {
            Message::Seek(at) => Some(at.as_millis() as i64),
            _ => None,
        })
        .collect();
    assert_eq!(seeks, vec![250, 500, 1000]);
}

#[test]
fn a_scrolled_spectrogram_seeks_as_at_rest() {
    use crate::ui::core::widgets::gesture::testing::assert_same_when_scrolled;
    let src = analyzed(&sine(48000, 220.0, SR as f64));
    let state = synced(&src);
    let size = Size::new(1440.0, 300.0);
    let at = [Point::new(STACK_LEFT + 400.0, 150.0)];
    assert_same_when_scrolled(size, &at, || spectrogram(&src, &state));
}

/// Hand-built metrics on the production framing whose readouts change at a
/// frame boundary: frames 0..19 sing A3 (F1 300 Hz), frames 20..39 sing C4
/// (F1 750 Hz). A playhead two hops early or late reads the wrong side.
fn step_metrics() -> Arc<VoiceMetrics> {
    let n = 40;
    let curve =
        |lo: f32, hi: f32| -> Vec<f32> { (0..n).map(|f| if f < 20 { lo } else { hi }).collect() };
    Arc::new(VoiceMetrics {
        frames: n,
        hop: HOP,
        fft_size: FFT,
        sample_rate: SR,
        ring: curve(-10.0, -10.0),
        tilt: curve(-5.0, -5.0),
        cpp: curve(10.0, 10.0),
        loudness: curve(-20.0, -20.0),
        f0: curve(220.0, 261.6256),
        f1: curve(300.0, 750.0),
        f2: curve(2300.0, 1150.0),
        f3: vec![f32::NAN; n],
        h1h2: vec![f32::NAN; n],
        steady: None,
        active: vec![1; n],
        h1h2_avg: f64::NAN,
        ring_avg: -10.0,
        tilt_avg: -5.0,
        cpp_avg: 10.0,
        peak_dbfs: f64::NAN,
        clipped_fraction: 0.0,
        snr_db: f64::NAN,
    })
}

#[test]
fn the_timbre_bar_and_the_vowel_chart_read_the_same_frame() {
    let step = step_metrics();
    // The last A3 frame's centre (224 ms): a start-anchored mapping reads
    // two hops ahead, into the C4 frames.
    let at_last_a3 = Duration::from_millis(round_to_i64(centre_seconds(19) * 1000.0) as u64);
    let src = Source {
        track: Some(track(500)),
        metrics: Some(Arc::clone(&step)),
        duration_ms: 500,
        position: at_last_a3,
        ..Source::default()
    };
    let state = VoiceprintState::new();
    let shown = texts(&mut simulator(timbre, &src, &state, DOCK));
    assert!(shown.iter().any(|t| t == "220 Hz"), "{shown:?}");
    assert!(shown.iter().any(|t| t == "A3 0¢"), "{shown:?}");
    assert_eq!(vowel_formants(at_last_a3, 500, 0, &step), (300.0, 2300.0));
    simulator(vowel, &src, &state, DOCK)
        .snapshot(&app_theme())
        .expect("the vowel tab draws");
}

// ------------------------------------------------- playhead_repaint_test

/// A headless renderer to draw a rebuilt interface with.
fn renderer() -> iced::Renderer {
    iced_test::futures::futures::executor::block_on(<iced::Renderer as Headless>::new(
        Font::with_name("Fira Sans"),
        Pixels(16.0),
        None,
    ))
    .expect("a headless renderer")
}

fn still_layer_draws() -> usize {
    STILL_LAYER_DRAWS.with(std::cell::Cell::get)
}

/// Rebuilds a tab across frames as the app does — a new view each frame,
/// diffed into the last frame's widget tree — and counts what each frame's
/// still layers recorded.
struct Frames {
    renderer: iced::Renderer,
    cache: user_interface::Cache,
}

impl Frames {
    fn new() -> Self {
        Self {
            renderer: renderer(),
            cache: user_interface::Cache::default(),
        }
    }

    /// Draws a frame of `tab` over `src`; how many still layers recorded.
    fn draw(&mut self, tab: Tab, src: &Source) -> usize {
        self.draw_in(tab, src, DOCK)
    }

    /// [`Frames::draw`], the dock `size`.
    fn draw_in(&mut self, tab: Tab, src: &Source, size: Size) -> usize {
        let before = still_layer_draws();
        let state = VoiceprintState::new();
        let mut ui = UserInterface::build(
            tab(src, &state),
            size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        ui.draw(
            &mut self.renderer,
            &app_theme(),
            &iced::advanced::renderer::Style {
                text_color: Color::WHITE,
            },
            mouse::Cursor::Unavailable,
        );
        self.cache = ui.into_cache();
        still_layer_draws() - before
    }
}

#[test]
fn a_playhead_tick_leaves_the_timbre_curves_and_the_register_map_alone() {
    // The metrics bar's readouts change on each tick; the curves (every frame
    // of the take) and the register map must not be recorded again.
    for tab in [timbre as Tab, register as Tab] {
        let mut src = analyzed(&sine(48000, 220.0, SR as f64));
        let mut frames = Frames::new();
        src.position = Duration::from_millis(100);
        assert_eq!(frames.draw(tab, &src), 1, "the first frame records it");
        for ms in (116..=260).step_by(16) {
            src.position = Duration::from_millis(ms);
            assert_eq!(frames.draw(tab, &src), 0, "a tick at {ms} ms");
        }
    }
}

#[test]
fn a_screen_notification_leaves_the_still_layers_alone() {
    // Every notification of the screen (a fader tick on any lane) rebuilds
    // the dock's tab; a layer keyed by what it shows is not re-recorded.
    for tab in [timbre as Tab, register as Tab] {
        let mut src = analyzed(&sine(48000, 220.0, SR as f64));
        let mut frames = Frames::new();
        assert_eq!(frames.draw(tab, &src), 1);
        src.revision += 1;
        assert_eq!(frames.draw(tab, &src), 0);
        // A new analysis (a new Arc) is drawn again.
        let again = analyzed(&sine(48000, 220.0, SR as f64));
        src.metrics = again.metrics;
        src.register = again.register;
        assert_eq!(frames.draw(tab, &src), 1, "a new analysis redraws");
    }
}

fn steady_masks() -> usize {
    STEADY_MASKS.with(std::cell::Cell::get)
}

#[test]
fn the_timbre_curves_work_out_a_takes_steady_frames_once() {
    // Each of the four curves worked out the take's steady frames again
    // (every frame and its note changes) on every recording of the tab.
    let mut src = analyzed(&sine(48000, 220.0, SR as f64));
    let mut frames = Frames::new();
    let before = steady_masks();
    assert_eq!(frames.draw(timbre, &src), 1);
    assert_eq!(steady_masks() - before, 1, "once for the four curves");
    // A resize records the curves again, over the same frames.
    let taller = Size::new(DOCK.width, DOCK.height + 40.0);
    assert_eq!(frames.draw_in(timbre, &src, taller), 1);
    assert_eq!(steady_masks() - before, 1, "a resize keeps them");
    // A new analysis (a new Arc) has its own.
    src.metrics = analyzed(&sine(48000, 220.0, SR as f64)).metrics;
    assert_eq!(frames.draw_in(timbre, &src, taller), 1);
    assert_eq!(steady_masks() - before, 2, "a new analysis works them out");
}

// ----------------------------------------------------------- the pieces

/// Curve `c` of `m` as the timbre tab draws it, over `m`'s steady frames,
/// scaled to its own range (no least span).
fn curve_of(m: &VoiceMetrics, c: &[f32], duration_ms: i64, size: Size) -> Vec<Vec<Point>> {
    timbre_curve(m, &m.steady_frames(), c, 0.0, duration_ms, size)
}

/// The top and bottom of a curve's points.
fn extent(runs: &[Vec<Point>]) -> (f32, f32) {
    let ys = runs.iter().flatten().map(|p| p.y);
    let top = ys.clone().fold(f32::INFINITY, f32::min);
    (top, ys.fold(f32::NEG_INFINITY, f32::max))
}

#[test]
fn a_timbre_curve_that_moves_less_than_its_span_reads_small() {
    // A tilt that held two values a fraction of a dB apart lay along the
    // plot's top on one note and its bottom on the next.
    let mut m = VoiceMetrics::clone(&step_metrics());
    m.f0 = vec![220.0; 40];
    m.tilt = (0..40)
        .map(|f| if f < 20 { -12.0 } else { -11.5 })
        .collect();
    let size = Size::new(500.0, 100.0);
    let steady = m.steady_frames();
    let runs = timbre_curve(&m, &steady, &m.tilt, TILT_SPAN_DB, 500, size);
    let (top, bottom) = extent(&runs);
    // Half a dB of 20: 2% of the plot's 86%, about its middle.
    assert!((bottom - top - 2.15).abs() < 1e-3, "{top} {bottom}");
    assert!((top + bottom - 100.0).abs() < 1e-3, "{top} {bottom}");
    // A curve that holds one value draws level across the middle.
    m.tilt = vec![-12.0; 40];
    let runs = timbre_curve(&m, &steady, &m.tilt, TILT_SPAN_DB, 500, size);
    assert_eq!(extent(&runs), (50.0, 50.0));
}

#[test]
fn a_timbre_curve_that_moves_more_than_its_span_fills_the_plot() {
    let mut m = VoiceMetrics::clone(&step_metrics());
    m.f0 = vec![220.0; 40];
    // 31 dB over the steady frames 4..36, more than H1−H2's 16.
    m.h1h2 = (0..40).map(|f| f as f32 - 10.0).collect();
    let size = Size::new(500.0, 100.0);
    let runs = timbre_curve(&m, &m.steady_frames(), &m.h1h2, H1H2_SPAN_DB, 500, size);
    let (top, bottom) = extent(&runs);
    // 7% in from each edge, inside the frame.
    assert!((top - 7.0).abs() < 1e-3 && (bottom - 93.0).abs() < 1e-3);
}

#[test]
fn the_timbre_readouts_say_what_they_read_and_why_they_read_none() {
    // The F0 readout read "Pitch (F0)" beside the Pitch lane's "Note at
    // playhead", a moment's pitch and a note's median that read apart.
    let mut src = analyzed(&sine(48000, 220.0, SR as f64));
    src.position = Duration::from_millis(500);
    let state = VoiceprintState::new();
    let shown = texts(&mut simulator(timbre, &src, &state, DOCK));
    assert!(shown.iter().any(|t| t == F0_LABEL), "{shown:?}");
    assert_eq!(F0_LABEL, "Pitch (F0) at playhead");
    assert!(F0_TIP.contains("median"));
    // A take's timbre readouts say where they read "—".
    let tip = take_timbre_tip("Spectral tilt");
    assert!(
        tip.ends_with(
            "Reads “—” where no note is held: between notes, and as a note starts, ends or \
             changes pitch. In quick runs, trills and glides between notes, some note changes \
             still show a value, and under a wide vibrato it can read “—” mid-note."
        ),
        "{tip}"
    );
}

#[test]
fn a_seek_maps_the_panel_back_onto_the_absolute_timeline() {
    // Subject-local [0, dur] → absolute start + local.
    assert_eq!(
        seek_target(50.0, 200.0, 1000, 4000),
        Duration::from_millis(4250)
    );
    assert_eq!(
        seek_target(-20.0, 200.0, 1000, 4000),
        Duration::from_millis(4000)
    );
    assert_eq!(
        seek_target(900.0, 200.0, 1000, 4000),
        Duration::from_millis(5000)
    );
    // A zero-length subject seeks to its start.
    assert_eq!(
        seek_target(50.0, 200.0, 0, 4000),
        Duration::from_millis(4000)
    );
}

#[test]
fn the_playhead_maps_into_the_subject_only_inside_its_span() {
    let at = |ms| local_seconds(Duration::from_millis(ms), 1000, 4000);
    assert_eq!(at(4000), Some(0.0));
    assert_eq!(at(4250), Some(0.25));
    assert_eq!(at(5000), Some(1.0));
    assert_eq!(at(3999), None);
    assert_eq!(at(5001), None);
    // Whole milliseconds, as Dart's inMilliseconds.
    assert_eq!(
        local_seconds(Duration::from_micros(4_250_900), 1000, 4000),
        Some(0.25)
    );
}

#[test]
fn the_pitch_tab_hands_its_lane_the_subject_span() {
    let lane = track(3000);
    // A whole-lane subject passes the lane through.
    assert!(Arc::ptr_eq(&pitch_subject(&lane, 0, 3000), &lane));
    // One clip of a multi-clip lane: a single-clip view of the subject axis.
    let subject = pitch_subject(&lane, 1200, 800);
    assert_eq!(subject.start_ms(), 1200);
    assert_eq!(subject.duration_ms(), 800);
    assert_eq!(subject.clips.len(), 1);
    assert_eq!(subject.clips[0].id, "t1-analysis-subject");
    assert_eq!(subject.clips[0].audio_file_path, "/x.wav");
    assert_eq!(subject.id, lane.id);
}

// A Mac's renderer cuts a canvas's text at its edge: of "5 kHz", centered on
// the top of the spectrogram, only the lower half showed.
#[test]
fn the_top_frequency_is_written_inside_the_axis() {
    use crate::ui::core::widgets::animated::testing::Frames;

    let mut window = Frames::new(Size::new(AXIS_WIDTH, 140.0));
    let axis = canvas_widget(FreqAxisPainter { max_hz: 5000.0 })
        .width(AXIS_WIDTH)
        .height(100);
    let view: Element<'_, ()> = iced::widget::column![Space::new().height(20), axis].into();
    window.frame(view, &[], iced::time::Instant::now());
    let ink =
        |top: f32, bottom: f32| window.ink(Point::new(0.0, top), Point::new(AXIS_WIDTH, bottom));
    assert_eq!(ink(0.0, 20.0), 0, "nothing above the axis");
    assert!(ink(20.0, 24.0) > 0x40, "the top label's upper half");
    assert!(
        ink(36.0, 40.0) > 0x40,
        "the next one's, centered on its line"
    );
}

#[test]
fn the_khz_labels_sit_on_their_frequencies() {
    let labels = freq_axis_labels(5000.0, 500.0);
    assert_eq!(labels.len(), 6);
    assert_eq!(labels[0], (0, 0.0, Alignment::Left));
    assert_eq!(labels[2], (2, 200.0, Alignment::Center));
    assert_eq!(labels[5], (5, 500.0, Alignment::Right));
    // Not on a kHz boundary: the last label is the last whole kHz.
    let labels = freq_axis_labels(4500.0, 450.0);
    assert_eq!(labels.last().copied(), Some((4, 400.0, Alignment::Right)));
    assert!(freq_axis_labels(f64::INFINITY, 450.0).is_empty());
}

// The spectrogram's axis read "1k", "2k" beside the power spectrum's and
// the LTAS's "1 kHz": every frequency axis in the dock writes the unit.
#[test]
fn every_frequency_axis_writes_its_unit() {
    assert_eq!(khz_label(0), "0 kHz");
    assert_eq!(khz_label(5), "5 kHz");
}

// The F0 and H1−H2 readouts' tips ended with no full stop, where the
// app's other sentence tips (Ring's, the Singer's formant's) end with one.
#[test]
fn the_readouts_tips_end_as_sentences() {
    for tip in [F0_TIP, H1H2_TIP, RING_TIP, SINGERS_FORMANT_TIP] {
        assert!(tip.ends_with('.'), "{tip}");
    }
}

#[test]
fn a_timbre_curve_breaks_at_gaps_and_a_flat_one_draws_nothing() {
    let mut m = VoiceMetrics::clone(&step_metrics());
    m.ring = (0..40)
        .map(|f| if f == 10 { f32::NAN } else { f as f32 })
        .collect();
    // One note: the fixture's change from A3 to C4 would cut the run too
    // (`VoiceMetrics::steady_frames`).
    m.f0 = vec![220.0; 40];
    let size = Size::new(500.0, 100.0);
    let runs = curve_of(&m, &m.ring, 500, size);
    // A non-finite value breaks the line, but is no silence: the frames
    // beside it are drawn (the take's first and last four are not, a
    // window's worth at its ends).
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].len(), 6);
    assert_eq!(runs[1].len(), 25);
    // The extremes sit 7% in from the edges.
    let ys: Vec<f32> = runs.iter().flatten().map(|p| p.y).collect();
    assert!((ys[0] - 93.0).abs() < 1e-3);
    assert!((ys.last().unwrap() - 7.0).abs() < 1e-3);
    // Frames at their window centres on the time axis.
    assert!((runs[0][0].x as f64 - m.time_of_frame(4) * 1000.0).abs() < 1e-3);
    // The step's flat RING... here CPP: one value, no range.
    assert!(curve_of(&m, &m.cpp, 500, size).is_empty());
    assert!(curve_of(&m, &m.f3, 500, size).is_empty());
    assert!(curve_of(&m, &m.ring, 0, size).is_empty());
}

#[test]
fn a_timbre_curve_breaks_where_there_is_no_voice_and_scales_to_the_voice() {
    // Between notes the analysis still measures ring and CPP, as finite
    // extremes: the curves drew them as full-height blocks, and squashed
    // the voiced part flat.
    let mut m = VoiceMetrics::clone(&step_metrics());
    let silent = |f: usize| (15..25).contains(&f);
    m.active = (0..40).map(|f| u8::from(!silent(f))).collect();
    m.f0 = (0..40)
        .map(|f| if silent(f) { f32::NAN } else { 220.0 })
        .collect();
    m.ring = (0..40)
        .map(|f| {
            if silent(f) {
                -100.0
            } else {
                -10.0 + f as f32 * 0.1
            }
        })
        .collect();
    let size = Size::new(500.0, 100.0);
    let runs = curve_of(&m, &m.ring, 500, size);
    assert_eq!(runs.iter().map(Vec::len).collect::<Vec<_>>(), [7, 7]);
    // The voiced extremes fill the plot, 7% in from its edges.
    let ys: Vec<f32> = runs.iter().flatten().map(|p| p.y).collect();
    assert!((ys[0] - 93.0).abs() < 1e-3, "{}", ys[0]);
    assert!((ys.last().unwrap() - 7.0).abs() < 1e-3);
    // An audible frame with no pitch (breath) is no voice either.
    m.active = vec![1; 40];
    assert_eq!(curve_of(&m, &m.ring, 500, size).len(), 2);
}

/// Two notes on the production framing, frames 0..95 and 105..200, whose
/// ring reads -10 dB or so, but -40 dB over the frames whose window holds
/// the step into or out of the silence between them: the first 2 and the
/// last 4 of each, as the analysis read a take's.
fn notes_with_edges() -> VoiceMetrics {
    let n = 200;
    let mut m = VoiceMetrics::clone(&step_metrics());
    m.frames = n;
    let silent = |f: usize| (95..105).contains(&f);
    let edge = |f: usize| matches!(f, 0..=1 | 91..=94 | 105..=106 | 196..=199);
    m.active = (0..n).map(|f| u8::from(!silent(f))).collect();
    m.f0 = (0..n)
        .map(|f| if silent(f) { f32::NAN } else { 220.0 })
        .collect();
    m.ring = (0..n)
        .map(|f| {
            if edge(f) {
                -40.0
            } else {
                -10.0 + (f % 10) as f32 * 0.1
            }
        })
        .collect();
    m.loudness = vec![-12.0; n];
    m
}

#[test]
fn a_notes_edge_frames_neither_draw_nor_set_a_timbre_curves_scale() {
    // The frames at a note's ends (their window over the step into the
    // silence beside it) read far past the rest: each drew as a spike, and
    // the voice between them lay flat in a tenth of the plot. Leaving out
    // only a note's first and last frame left the spikes the next frames in
    // drew.
    let m = notes_with_edges();
    // A millisecond a pixel.
    let size = Size::new(3000.0, 100.0);
    let runs = curve_of(&m, &m.ring, 3000, size);
    // Each note less a window's worth (4 frames) at each end.
    assert_eq!(runs.iter().map(Vec::len).collect::<Vec<_>>(), [87, 87]);
    let x = |f: usize| (m.time_of_frame(f as i64) * 1000.0) as f32;
    assert!((runs[0][0].x - x(4)).abs() < 1e-3);
    assert!((runs[0][86].x - x(90)).abs() < 1e-3);
    assert!((runs[1][0].x - x(109)).abs() < 1e-3);
    // The voice fills the plot, 7% in from its edges.
    let ys: Vec<f32> = runs.iter().flatten().map(|p| p.y).collect();
    let top = ys.iter().copied().fold(f32::INFINITY, f32::min);
    let bottom = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    assert!((top - 7.0).abs() < 1e-3 && (bottom - 93.0).abs() < 1e-3);
}

#[test]
fn at_a_notes_edge_the_timbre_readouts_read_what_the_curve_does() {
    // At the playhead on a note's edge frames the Ring readout read the
    // extreme the curve leaves out, far from the average under it.
    let mut m = notes_with_edges();
    (m.ring_avg, m.tilt_avg, m.cpp_avg) = m.timbre_averages();
    assert!((m.ring_avg - -9.55).abs() < 0.01, "{}", m.ring_avg);
    let avg = format!(
        "avg {} dB",
        to_string_as_fixed(m.ring_avg, 1).replacen('-', "−", 1)
    );
    let m = Arc::new(m);
    let at = |f: i64| Duration::from_millis(round_to_i64(m.time_of_frame(f) * 1000.0) as u64);
    let src = |position| Source {
        track: Some(track(3000)),
        metrics: Some(Arc::clone(&m)),
        duration_ms: 3000,
        position,
        ..Source::default()
    };
    let state = VoiceprintState::new();
    for edge in [1, 3, 92, 105, 106, 198] {
        let shown = texts(&mut simulator(timbre, &src(at(edge)), &state, DOCK));
        assert!(
            !shown.iter().any(|t| t.contains("40.0")),
            "frame {edge}: {shown:?}"
        );
        // The pitch holds to the note's ends.
        assert!(
            shown.iter().any(|t| t == "220 Hz"),
            "frame {edge}: {shown:?}"
        );
        assert!(shown.contains(&avg), "frame {edge}: {shown:?}");
    }
    let shown = texts(&mut simulator(timbre, &src(at(50)), &state, DOCK));
    assert!(shown.iter().any(|t| t == "−10.0"), "{shown:?}");
    // The reading whole (the widget tree's) with the minus its average
    // has: it read "-10.0 dB" over "avg −9.6 dB".
    assert!(shown.iter().any(|t| t == "−10.0 dB"), "{shown:?}");
    assert!(!shown.iter().any(|t| t.starts_with('-')), "{shown:?}");
}

// Only NaN read "—": an infinite level read "-Infinity dB", its hyphen
// kept, as did an infinite average under it.
#[test]
fn an_infinite_timbre_reading_reads_as_none() {
    let mut m = notes_with_edges();
    m.h1h2 = vec![f32::NEG_INFINITY; m.frames];
    m.h1h2_avg = f64::NEG_INFINITY;
    let m = Arc::new(m);
    let at = Duration::from_millis(round_to_i64(m.time_of_frame(50) * 1000.0) as u64);
    let src = Source {
        track: Some(track(3000)),
        metrics: Some(Arc::clone(&m)),
        duration_ms: 3000,
        position: at,
        ..Source::default()
    };
    let state = VoiceprintState::new();
    let shown = texts(&mut simulator(timbre, &src, &state, DOCK));
    for want in ["\u{2014}", "avg \u{2014}"] {
        assert!(shown.iter().any(|t| t == want), "{want}: {shown:?}");
    }
    assert!(!shown.iter().any(|t| t.contains("Infinity")), "{shown:?}");
}

// A reading just under zero read "−0.0 dB": Ring's, here, and H1−H2's,
// whose average is set the same way.
#[test]
fn a_timbre_reading_just_under_zero_reads_zero() {
    let mut m = notes_with_edges();
    m.ring = m
        .ring
        .iter()
        .map(|&r| if r < -30.0 { r } else { -0.04 })
        .collect();
    m.h1h2 = vec![-0.03; m.frames];
    (m.ring_avg, m.tilt_avg, m.cpp_avg) = m.timbre_averages();
    m.h1h2_avg = m.h1h2_average();
    let m = Arc::new(m);
    let at = Duration::from_millis(round_to_i64(m.time_of_frame(50) * 1000.0) as u64);
    let src = Source {
        track: Some(track(3000)),
        metrics: Some(Arc::clone(&m)),
        duration_ms: 3000,
        position: at,
        ..Source::default()
    };
    let state = VoiceprintState::new();
    let shown = texts(&mut simulator(timbre, &src, &state, DOCK));
    for want in ["0.0 dB", "avg 0.0 dB"] {
        assert!(shown.iter().any(|t| t == want), "{want}: {shown:?}");
    }
    assert!(
        !shown
            .iter()
            .any(|t| t.contains("\u{2212}0.0") || t.contains("-0.0")),
        "{shown:?}"
    );
}

#[test]
fn the_timbre_tab_reads_h1h2_as_it_reads_the_curves_it_lists() {
    // The legend listed H1−H2 and the tab drew it, but no readout said its
    // value or average, as Ring, Tilt and CPP's do. It reads by their rule:
    // steady frames only, and the take's average over them.
    let mut m = notes_with_edges();
    m.h1h2 = (0..m.frames)
        .map(|f| if m.ring[f] < -30.0 { 25.0 } else { 3.5 })
        .collect();
    m.h1h2_avg = m.h1h2_average();
    assert_eq!(m.h1h2_avg, 3.5, "the edges left out");
    let m = Arc::new(m);
    let at = |f: i64| Duration::from_millis(round_to_i64(m.time_of_frame(f) * 1000.0) as u64);
    let src = |position| Source {
        track: Some(track(3000)),
        metrics: Some(Arc::clone(&m)),
        duration_ms: 3000,
        position,
        ..Source::default()
    };
    let state = VoiceprintState::new();
    let shown = texts(&mut simulator(timbre, &src(at(50)), &state, DOCK));
    for want in ["H1−H2", "3.5 dB", "avg 3.5 dB"] {
        assert!(shown.iter().any(|t| t == want), "{want}: {shown:?}");
    }
    let shown = texts(&mut simulator(timbre, &src(at(92)), &state, DOCK));
    assert!(!shown.iter().any(|t| t.contains("25.0")), "{shown:?}");
    // Live, with the session's average: a second of voice, as the averages
    // run `steady_reach` (480 ms) behind it.
    let live = live(&sine(48000, 220.0, SR as f64));
    let shown = texts(&mut simulator(timbre, &live, &state, DOCK));
    let avg = live.monitor.as_ref().unwrap().read().h1h2_avg();
    assert!(avg.is_finite());
    assert!(shown.iter().any(|t| t == "H1−H2"), "{shown:?}");
}

#[test]
fn the_spectrogram_keys_its_singers_formant_band_as_power_does() {
    // The shaded band had no entry in the spectrogram's legend.
    let src = analyzed(&sine(24000, 220.0, SR as f64));
    let state = synced(&src);
    let shown = texts(&mut simulator(spectrogram, &src, &state, DOCK));
    for label in ["F0", "F1", "Singer\u{2019}s formant"] {
        assert!(shown.iter().any(|t| t == label), "{label} in {shown:?}");
    }
}

// An empty plot, with the playhead past the end of the take or before it.
#[test]
fn the_power_tab_says_that_the_playhead_is_outside_the_take() {
    let mut src = analyzed(&sine(SR as usize, 220.0, SR as f64));
    let state = VoiceprintState::new();
    for (at_ms, outside) in [(500, false), (1500, true), (0, false)] {
        src.position = Duration::from_millis(at_ms);
        let mut ui = simulator(power, &src, &state, DOCK);
        assert_eq!(ui.find(FIND_TAKE_HINT).is_ok(), outside, "{at_ms} ms");
    }
}

#[test]
fn the_vibrato_tab_says_vibrato_once() {
    // A straight tone read "Vibrato" as the tab's title and again as its
    // readout's label.
    let src = analyzed(&sine(SR as usize * 2, 220.0, SR as f64));
    let state = VoiceprintState::new();
    let shown = texts(&mut simulator(vibrato, &src, &state, DOCK));
    assert_eq!(
        shown.iter().filter(|t| *t == "Vibrato").count(),
        1,
        "{shown:?}"
    );
    assert!(shown.iter().any(|t| t == "straight tone"), "{shown:?}");
}

/// A take of nothing (macOS with the microphone not allowed) had numbers: its
/// LTAS was one block with two readings of 0 dB, and it was a straight tone.
/// What gives none says that nothing was sung, and not "Sing a passage…": in
/// front of a recording that was an order to sing at it. Pitch, Timbre and
/// Vowel said nothing: an empty plot beside a row of dashes. Nor did the
/// Spectrogram and Power. Each says what the take's Loudness lane does.
#[test]
fn a_silent_take_has_no_readings_in_any_tab() {
    let mut src = analyzed(&vec![0.0; SR as usize * 3]);
    src.position = Duration::from_millis(1500);
    let state = VoiceprintState::new();
    let or_live = format!("This recording is silent.\n{LIVE_HINT}");
    for tab in [
        ltas as Tab,
        register,
        vibrato,
        pitch,
        timbre,
        vowel,
        spectrogram,
        power,
    ] {
        let shown = texts(&mut simulator(tab, &src, &state, DOCK));
        assert_eq!(shown, [or_live.as_str()]);
    }
    let (spec, m) = (src.spectrogram.unwrap(), src.metrics.unwrap());
    assert_eq!(nothing_sung_in(&m), SILENT_HINT);
    let (column, formants) = power_readout(src.position, 3000, 0, &spec, Some(&m));
    assert!(!column.is_empty() && formants.iter().all(|hz| hz.is_nan()));
    let drawn = PowerSpectrumPainter::new(column, spec.bin_hz(), spec.max_hz).shape(500.0, 100.0);
    assert_eq!(drawn, None);
    let (f1, f2) = vowel_formants(src.position, 3000, 0, &m);
    assert!(f1.is_nan() && f2.is_nan());
}

/// Three seconds held with a wide vibrato, as the app analyses it: one note
/// in every tab. The Vibrato tab read "no held note" with the playhead in
/// it, the summary too, and the range was the notes either side.
#[test]
fn a_held_note_with_a_wide_vibrato_is_a_note_in_every_tab() {
    for cents in [60.0, 95.0, 120.0] {
        // A voice's first ten harmonics on A3.
        let mut phase = 0.0;
        let samples: Vec<f32> = (0..3 * SR)
            .map(|i| {
                let swing = (2.0 * PI * 5.5 * i as f64 / SR as f64).sin();
                phase += 2.0 * PI * 220.0 * 2f64.powf(cents * swing / 1200.0) / SR as f64;
                let voice: f64 = (1..=10)
                    .map(|k| (f64::from(k) * phase).sin() / f64::from(k))
                    .sum();
                (0.2 * voice) as f32
            })
            .collect();
        let mut src = analyzed(&samples);
        let state = VoiceprintState::new();
        for at_ms in [200, 1000, 1500, 2000, 2800] {
            src.position = Duration::from_millis(at_ms);
            let shown = texts(&mut simulator(vibrato, &src, &state, DOCK));
            assert!(
                shown.iter().any(|t| t.contains("5.5 Hz")),
                "±{cents} at {at_ms} ms: {shown:?}"
            );
        }
        let (m, p) = (src.metrics.unwrap(), src.profile.unwrap());
        let cells = summary_cells(&m, &p, None);
        assert_eq!(
            (cells[0].value.as_str(), cells[1].value.as_str()),
            ("100%", "5.5 Hz")
        );
        assert_eq!((p.low_midi, p.high_midi), (Some(57), Some(57)), "±{cents}");
        let note = playhead_note(Duration::from_millis(1500), 3000, 0, &m).expect("a note");
        assert_eq!(note.semitone, 57, "±{cents}");
        assert!(note.median_cents.abs() < 5.0, "±{cents}: {note:?}");
        assert!((note.hz() - 220.0).abs() < 0.7, "±{cents}: {note:?}");
        assert!(note.frames() + 5 > m.frames, "±{cents}: {note:?}");
    }
}

/// With the playhead before the take, or on a note too short to have a
/// vibrato, it read "None, straight tone": a judgement of nothing. And it
/// told the singer to hold a note "on the playhead": what helps is to move
/// the playhead, in a take that has a held note to move it to.
#[test]
fn the_vibrato_tab_judges_no_moment_without_a_held_note() {
    let state = VoiceprintState::new();
    let long = analyzed(&sine(SR as usize * 2, 220.0, SR as f64));
    let short = analyzed(&sine(SR as usize / 2, 220.0, SR as f64));
    for (src, at_ms, judged, hint) in [
        (&long, 1000, true, FIND_HELD_NOTE_HINT),
        (&long, 60_000, false, FIND_HELD_NOTE_HINT),
        (&short, 250, false, NO_NOTE_HELD_HINT),
    ] {
        let src = Source {
            track: src.track.clone(),
            metrics: src.metrics.clone(),
            duration_ms: src.duration_ms,
            position: Duration::from_millis(at_ms),
            ..Source::default()
        };
        let shown = texts(&mut simulator(vibrato, &src, &state, DOCK));
        let says = |what: &str| shown.iter().any(|t| t == what);
        assert_eq!(says("straight tone"), judged, "{at_ms}: {shown:?}");
        assert_eq!(says(NO_HELD_NOTE), !judged, "{at_ms}: {shown:?}");
        assert_eq!(says(hint), !judged, "{at_ms}: {shown:?}");
    }
}

#[test]
fn the_power_legend_lists_the_formants_it_marks() {
    // F3 was listed while no F3 line was drawn: the analysis found none
    // at that frame (step_metrics has F1 and F2 only).
    let src = Source {
        metrics: Some(step_metrics()),
        duration_ms: 500,
        position: Duration::from_millis(100),
        ..analyzed(&sine(24000, 220.0, SR as f64))
    };
    let state = VoiceprintState::new();
    let shown = texts(&mut simulator(power, &src, &state, DOCK));
    for label in [
        "F1",
        "F2",
        "Spectrum",
        "Envelope",
        "Singer\u{2019}s formant",
    ] {
        assert!(shown.iter().any(|t| t == label), "{label} in {shown:?}");
    }
    assert!(!shown.iter().any(|t| t == "F3"), "{shown:?}");
}

#[test]
fn on_the_shortest_dock_the_vowel_tab_scrolls_to_its_readouts() {
    // At the dock's least height (160, less its handle and tabs) the F2
    // readout was cut off, with no way to reach it.
    let src = Source {
        track: Some(track(500)),
        metrics: Some(step_metrics()),
        duration_ms: 500,
        position: Duration::from_millis(100),
        ..Source::default()
    };
    let state = VoiceprintState::new();
    let mut ui = simulator(vowel, &src, &state, Size::new(1100.0, 121.0));
    let visible = |ui: &mut Simulator<'_, Message>, label: &str| {
        ui.find(label)
            .ok()
            .and_then(|t| t.visible_bounds())
            .is_some_and(|v| v.height > 1.0)
    };
    assert!(!visible(&mut ui, "Reference"), "the key lies below");
    ui.point_at(Point::new(500.0, 60.0));
    let _ = ui.simulate([iced::Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -400.0 },
    })]);
    assert!(visible(&mut ui, "2300"), "F2's value scrolled into view");
    assert!(visible(&mut ui, "Reference"));
}

// The Vowel tab named no vowel, beside the Vocal tract tab's map reading
// "Vowel · “oh”", and its chart had no axis named: which way each formant
// ran was the singer's guess. It names the vowel nearest by the map's own
// rule, and its axes, each arrow pointing the way it grows.
#[test]
fn the_vowel_tab_names_the_nearest_vowel_and_its_axes() {
    use crate::ui::song_practice_detail::widgets::vocal_tract_view::readouts::nearest_vowel;
    let at = |ms: u64| Source {
        track: Some(track(500)),
        metrics: Some(step_metrics()),
        duration_ms: 500,
        position: Duration::from_millis(ms),
        ..Source::default()
    };
    let state = VoiceprintState::new();
    // At 100 ms the take sings F1 300, F2 2300 Hz: "ee" on the map.
    let src = at(100);
    let (f1, f2) = vowel_formants(src.position, 500, 0, &step_metrics());
    assert_eq!(nearest_vowel(f1 as f32, f2 as f32), "ee");
    let shown = texts(&mut simulator(vowel, &src, &state, DOCK));
    let vowel_at = |shown: &[String]| {
        let i = shown
            .iter()
            .position(|t| t == VOWEL_LABEL)
            .expect("the readout");
        shown[i + 1].clone()
    };
    assert_eq!(vowel_at(&shown), "\u{201c}ee\u{201d}", "{shown:?}");
    assert!(shown.iter().any(|t| t == VOWEL_F2_AXIS), "{shown:?}");
    assert_eq!(VOWEL_F1_AXIS, "\u{2190} Openness (F1)");
    assert_eq!(VOWEL_F2_AXIS, "\u{2190} Frontness (F2)");
    // Past the take: no formants, a dash.
    let shown = texts(&mut simulator(vowel, &at(900), &state, DOCK));
    assert_eq!(vowel_at(&shown), "\u{2014}", "{shown:?}");
}

// The Vowel tab's chart named its dots "i", "e", "a", "o" and "u" beside a
// readout naming the vowel “ee”, “eh”, “ah”, “oh” or “oo”: held on the
// chart's "a", the readout said “ah”, and its own “a” (the vowel of "cat")
// sat between the chart's "e" and "a". Then it showed five of the seven
// vowels the readout and the Vocal tract tab's map name, at places of its
// own: the readout could say “a” or “aw” with no such dot on the chart.
// The dots are the seven, where the readout places them, each the one the
// readout gives a voice on it.
#[test]
fn the_vowel_charts_dots_carry_the_names_its_readout_gives_them() {
    use crate::ui::core::widgets::spectrogram_painter::VOWEL_REFS;
    use crate::ui::song_practice_detail::widgets::vocal_tract_view::readouts::{
        quoted_vowel, VOWELS,
    };
    let dots: Vec<&str> = VOWEL_REFS.iter().map(|r| r.0).collect();
    assert_eq!(dots, ["ee", "eh", "a", "ah", "aw", "oh", "oo"]);
    for ((name, f1, f2), (_, map, map_f1, map_f2)) in VOWEL_REFS.into_iter().zip(VOWELS) {
        assert_eq!((name, f1 as f32, f2 as f32), (map, map_f1, map_f2));
        assert_eq!(
            quoted_vowel(f1 as f32, f2 as f32),
            format!("\u{201c}{name}\u{201d}"),
            "the readout on the {name} dot"
        );
    }
}

#[test]
fn the_timbre_readouts_read_a_dash_where_there_is_no_voice() {
    let mut m = VoiceMetrics::clone(&step_metrics());
    m.active = (0..40).map(|f| u8::from(f >= 20)).collect();
    m.f0 = (0..40)
        .map(|f| if f < 20 { f32::NAN } else { 261.6 })
        .collect();
    m.ring = vec![-100.8; 40];
    let src = Source {
        track: Some(track(500)),
        metrics: Some(Arc::new(m)),
        duration_ms: 500,
        position: Duration::from_millis(100),
        ..Source::default()
    };
    let state = VoiceprintState::new();
    let shown = texts(&mut simulator(timbre, &src, &state, DOCK));
    assert!(!shown.iter().any(|t| t.contains("100.8")), "{shown:?}");
}

// The live bar ran from chest's colour to head's, and the label over it was
// tinted along the way: "Head" at 0.62 read in all but mix's.
#[test]
fn the_live_meter_shows_where_each_register_begins() {
    use crate::ui::core::widgets::animated::testing::{near, Frames};
    let mut window = Frames::new(Size::new(280.0, 40.0));
    window.frame(register_meter(f64::NAN), &[], iced::time::Instant::now());
    let y = METER_OVERHANG + METER_BAR / 2.0;
    for (score, register) in [
        (0.05, Register::Chest),
        (0.38, Register::Chest),
        (0.42, Register::Mix),
        (0.58, Register::Mix),
        (0.62, Register::Head),
        (0.95, Register::Head),
    ] {
        let at = window.pixel(Point::new(score * 280.0, y));
        assert!(near(at, register_color(register)), "{score}: {at:?}");
        assert_eq!(Register::of(f64::from(score)), register);
    }
}

#[test]
fn the_register_marker_stays_on_its_bar() {
    assert_eq!(register_marker_left(f64::NAN, 280.0), None);
    assert_eq!(register_marker_left(0.0, 280.0), Some(0.0));
    assert_eq!(register_marker_left(0.5, 280.0), Some(138.5));
    assert_eq!(register_marker_left(1.0, 280.0), Some(277.0));
    assert_eq!(register_marker_left(7.0, 280.0), Some(277.0));
}

#[test]
fn the_vowel_chart_keeps_its_aspect() {
    assert_eq!(aspect_fit(Size::new(1300.0, 200.0), 1.3), (260.0, 200.0));
    assert_eq!(aspect_fit(Size::new(130.0, 200.0), 1.3), (130.0, 100.0));
}

#[test]
fn the_source_toggle_selects_the_take_or_the_live_mic() {
    for live in [false, true] {
        let mut ui = Simulator::new(source_toggle(live));
        ui.click("Live").expect("the Live segment");
        ui.click("Take").expect("the Take segment");
        let selected: Vec<bool> = ui
            .into_messages()
            .filter_map(|m| match m {
                Message::SelectLive(live) => Some(live),
                _ => None,
            })
            .collect();
        assert_eq!(selected, vec![true, false]);
    }
}

#[test]
fn the_take_image_follows_the_shown_spectrogram_and_goes_with_it() {
    let a = analyzed(&sine(4800, 220.0, SR as f64));
    let mut state = VoiceprintState::new();
    let request = state.sync_request(&a).expect("a first take renders");
    // The same take again: nothing to render.
    assert!(state.sync_request(&a).is_none());
    state.rendered(request.run());
    assert!(state.image.image().is_some());
    assert!(state.shows(a.spectrogram.as_ref().unwrap()));

    // Another take: the old image goes at once, the new one renders.
    let b = analyzed(&sine(4800, 330.0, SR as f64));
    let request = state.sync_request(&b).expect("a new take renders");
    assert!(state.image.image().is_none());
    assert!(!state.shows(a.spectrogram.as_ref().unwrap()));
    state.rendered(request.run());
    assert!(state.image.image().is_some());

    // Live, loading or nothing to show: the image is let go.
    for gone in [
        live(&[0.0; 512]),
        Source {
            loading: true,
            ..analyzed(&sine(4800, 330.0, SR as f64))
        },
        Source::default(),
    ] {
        let mut state = synced(&b);
        assert!(state.image.image().is_some());
        assert!(state.sync_request(&gone).is_none());
        assert!(state.image.image().is_none());
        assert!(state.shown.is_none());
    }
}

#[test]
fn another_takes_image_never_stands_in() {
    // A state still holding take A's image, asked to show take B before the
    // host synced: B's stack draws no image rather than A's.
    let a = analyzed(&sine(4800, 220.0, SR as f64));
    let b = analyzed(&sine(4800, 330.0, SR as f64));
    let state = synced(&a);
    assert!(!state.shows(b.spectrogram.as_ref().unwrap()));
    simulator(spectrogram, &b, &state, DOCK)
        .snapshot(&app_theme())
        .expect("draws");
}

#[test]
fn a_nan_bin_in_the_power_spectrum_reads_as_the_top_of_the_scale() {
    // Audio carrying a non-finite sample leaves NaN bins in its spectrogram.
    // Dart's clamp sends them to the top of the panel; a NaN coordinate
    // reached the path builder instead, and the Power tab panicked drawing.
    let column: Arc<[f32]> = vec![0.0, f32::NAN, 10.0, 5.0].into();
    let shape = PowerSpectrumPainter::new(column, 50.0, 5000.0)
        .shape(300.0, 100.0)
        .expect("a column");
    assert!(shape
        .area
        .iter()
        .chain(&shape.envelope)
        .all(|&(x, y)| x.is_finite() && y.is_finite()));
    assert_eq!(shape.area[2].1, 0.0);
}

// ------------------------------------------------- the live panel's clip

#[test]
fn rounded_corners_cover_what_a_six_pixel_rounded_clip_left_out() {
    use crate::ui::core::widgets::animated::testing::{near, Frames};
    let red = Color::from_rgb(1.0, 0.0, 0.0);
    let view = || -> Element<'static, ()> {
        stack![
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(fill(red)),
            canvas_widget(RoundedCorners {
                radius: 6.0,
                backdrop: Studio::SURFACE,
            })
            .width(Length::Fill)
            .height(Length::Fill),
        ]
        .into()
    };
    let mut window = Frames::new(Size::new(40.0, 30.0));
    window.frame(view(), &[], iced::time::Instant::now());
    let at = |x: f32, y: f32| window.pixel(Point::new(x, y));
    // Each corner pixel is the backdrop; a pixel well inside each arc
    // (3.5 px from the corner, 3.5 from the arc's centre) shows the clip's
    // content, as do the edges past the corners and the middle.
    for (corner, inside) in [
        ((0.0, 0.0), (3.0, 3.0)),
        ((39.0, 0.0), (36.0, 3.0)),
        ((39.0, 29.0), (36.0, 26.0)),
        ((0.0, 29.0), (3.0, 26.0)),
    ] {
        assert!(near(at(corner.0, corner.1), Studio::SURFACE), "{corner:?}");
        assert!(near(at(inside.0, inside.1), red), "{inside:?}");
    }
    assert!(near(at(20.0, 0.0), red) && near(at(0.0, 15.0), red));
    assert!(near(at(20.0, 15.0), red));
}

// At 0:00 the playhead lay under the well's outline, two crumbs of it in the
// rounded corners; at the very end, past the last pixel column, nowhere.
#[test]
fn the_spectrograms_playhead_shows_at_both_ends() {
    use crate::ui::core::widgets::animated::testing::{near, Frames};
    let mut src = analyzed(&sine(48000, 220.0, SR as f64));
    let state = VoiceprintState::new();
    // The well: right of the axis, to the tab's padding.
    let (left, right) = (
        TAB_PADDING.left + AXIS_WIDTH,
        DOCK.width - TAB_PADDING.right,
    );
    let middle = DOCK.height / 2.0;
    for (at, x) in [(0, left), (src.duration_ms, right - 1.0)] {
        src.position = Duration::from_millis(at as u64);
        let mut window = Frames::new(DOCK);
        window.frame(spectrogram(&src, &state), &[], iced::time::Instant::now());
        for y in [middle - 20.0, middle, middle + 20.0] {
            let drawn = window.pixel(Point::new(x, y));
            assert!(near(drawn, Studio::PLAYHEAD), "{at} ms, y {y}: {drawn:?}");
        }
    }
}

#[test]
fn the_live_spectrogram_panel_is_clipped_round() {
    use crate::ui::core::widgets::animated::testing::{near, Frames};
    let src = live(&[]);
    let state = VoiceprintState::new();
    let mut window = Frames::new(DOCK);
    window.frame(spectrogram(&src, &state), &[], iced::time::Instant::now());
    // The panel ends the tab's padding in from the right and the bottom:
    // its corner pixel is the host's backdrop (the dock's), a few pixels in
    // from it (past the outline) the well.
    let corner = Point::new(
        DOCK.width - TAB_PADDING.right - 1.0,
        DOCK.height - TAB_PADDING.bottom - 1.0,
    );
    assert!(near(window.pixel(corner), BACKDROP));
    let inside = Point::new(corner.x - 5.0, corner.y - 5.0);
    assert!(near(window.pixel(inside), Studio::WELL));
    // A host that lays a card behind the tabs shows it there.
    let state = VoiceprintState::new().with_backdrop(Studio::SURFACE);
    let mut window = Frames::new(DOCK);
    window.frame(spectrogram(&src, &state), &[], iced::time::Instant::now());
    assert!(near(window.pixel(corner), Studio::SURFACE));
}

// LTAS and Power: the spectrum, its fill and its envelope ran down through
// the kHz labels at the well's foot and struck them through, worst at the
// dock's least height. They stop above the labels' band: what a loud
// spectrum draws there is what a silent one does.
#[test]
fn a_spectrum_strip_draws_nothing_over_its_khz_labels() {
    use crate::ui::core::widgets::animated::testing::Frames;
    let size = Size::new(640.0, 70.0);
    let draw = |bins: usize| {
        let strip = SpectrumStrip {
            column: Arc::from(vec![0.0; bins]),
            bin_hz: 5000.0 / 256.0,
            max_hz: 5000.0,
            formants: vec![600.0, 1100.0, 2600.0],
            min_ceil_db: None,
        };
        let mut frames = Frames::new(size);
        frames.frame(spectrum_strip(strip), &[], iced::time::Instant::now());
        frames
    };
    // A spectrum at its ceiling across, filling its plot; and none.
    let (loud, silent) = (draw(256), draw(0));
    let mid = Point::new(size.width / 2.0, size.height / 3.0);
    assert_ne!(loud.pixel(mid), silent.pixel(mid), "a plot drawn");
    let band = size.height - SPECTRUM_LABEL_BAND;
    for y in band as u32 + 1..size.height as u32 - 1 {
        for x in (AXIS_WIDTH as u32 + 2..size.width as u32 - 2).step_by(3) {
            let at = Point::new(x as f32, y as f32);
            assert_eq!(loud.pixel(at), silent.pixel(at), "({x}, {y})");
        }
    }
}

/// The shares as the Lean model rounds them (`verification/vectors/shares.json`,
/// theorems in `verification/VocaraVerify/Shares.lean`).
mod verified {
    use super::super::whole_shares;

    #[test]
    fn shares_are_rounded_as_the_verified_model_does_it() {
        let path = format!(
            "{}/../../verification/vectors/shares.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let rows: Vec<[i64; 6]> = serde_json::from_str(&text).expect("shares.json");
        assert!(rows.len() > 400);
        for row in rows {
            let [chest, mix, head, shown @ ..] = row;
            let shares = [chest, mix, head].map(|part| part as f64 / 1024.0);
            assert_eq!(whole_shares(shares), shown, "{shares:?}");
        }
    }

    // The proofs count in whole parts of a percent; the shares of a take are
    // counts of its frames times a rounded number.
    #[test]
    fn the_shares_of_any_count_of_frames_are_as_proved() {
        for all in 1..=150_i64 {
            let each = 100.0 / all as f64;
            for chest in 0..=all {
                for mix in 0..=all - chest {
                    let counts = [chest, mix, all - chest - mix];
                    let shown = whole_shares(counts.map(|n| n as f64 * each));
                    assert_eq!(shown.iter().sum::<i64>(), 100, "{counts:?}");
                    for (n, percent) in counts.into_iter().zip(shown) {
                        let off = percent * all - 100 * n;
                        assert!(off.abs() < all, "{counts:?} as {shown:?}");
                        let less = counts.iter().zip(shown).filter(|(m, _)| **m < n);
                        assert!(less.into_iter().all(|(_, p)| p <= percent), "{counts:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_vibrato_is_judged_by_what_it_reads() {
    for (hz, usual) in [
        (4.94, false),
        (4.95, true),
        (4.99, true),
        (5.01, true),
        (7.04, true),
        (7.06, false),
    ] {
        assert_eq!(is_usual_vibrato_rate(hz), usual, "{hz}");
    }
    assert!(is_even(0.1) && is_even(0.104), "10%");
    assert!(!is_even(0.106), "11%");
}
