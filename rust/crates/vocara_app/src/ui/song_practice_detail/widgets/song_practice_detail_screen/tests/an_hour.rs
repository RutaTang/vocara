//! The page over the longest take that is analysed, an hour of singing.

use std::sync::LazyLock;

use vocara_model::models::lyric_line::LyricLine;
use vocara_model::models::practice_note::PracticeNote;
use vocara_model::models::spectrogram::{column_stride, level_code, AnalysisFraming};
use vocara_model::models::technique_marker::TechniqueMarker;
use vocara_model::models::voice_metrics::{
    analyze_voice_profile, compute_ltas, steady_frames, VoiceProfileOptions,
};

use super::*;
use crate::ui::core::widgets::animated::testing::Frames;
use crate::ui::redrawn::points_drawn;
use crate::ui::song_practice_detail::view_model::analysis_cache::AnalysisLane;
use crate::ui::song_practice_detail::widgets::lyrics_panel::{self, RightTab};

const HOUR_MS: i64 = 3_600_000;
const RATE: i64 = 48_000;
const HOP: i64 = 512;

/// Numbers that jump about, the same at every run.
struct Jitter(u64);

impl Jitter {
    /// The next, from -1 to 1.
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    }
}

/// An hour's singing, note after note over two octaves with a breath after
/// each, every measure of it different at every frame.
fn metrics() -> VoiceMetrics {
    let frames = ((HOUR_MS / 1000 * RATE - 2048) / HOP + 1) as usize;
    let mut m = VoiceMetrics {
        frames,
        hop: HOP,
        fft_size: 2048,
        sample_rate: RATE,
        steady: None,
        h1h2_avg: 2.0,
        ring_avg: -18.0,
        tilt_avg: -14.0,
        cpp_avg: 14.0,
        peak_dbfs: -6.0,
        clipped_fraction: 0.0,
        snr_db: 40.0,
        ..VoiceMetrics::clone(&small_metrics())
    };
    let curves = [
        &mut m.ring,
        &mut m.tilt,
        &mut m.cpp,
        &mut m.loudness,
        &mut m.f0,
        &mut m.f1,
        &mut m.f2,
        &mut m.f3,
        &mut m.h1h2,
    ];
    let [ring, tilt, cpp, loudness, f0, f1, f2, f3, h1h2] = curves.map(|curve| {
        curve.clear();
        curve.reserve(frames);
        curve
    });
    m.active.clear();
    let mut jitter = Jitter(0x9E37_79B9_7F4A_7C15);
    while f0.len() < frames {
        let midi = (60.0 + jitter.next() * 12.0).round();
        let formants = [600.0, 1500.0, 2700.0].map(|hz: f64| hz * (1.0 + 0.3 * jitter.next()));
        let sung = (70.0 + jitter.next() * 45.0) as usize;
        let breath = (20.0 + jitter.next() * 15.0) as usize;
        for i in 0..(sung + breath).min(frames - f0.len()) {
            let voiced = i < sung;
            let held = |v: f64| {
                let v = if voiced { v } else { f64::NAN };
                v as f32
            };
            let vibrato = 0.4 * (i as f64 * 0.4).sin() + 0.05 * jitter.next();
            f0.push(held(440.0 * 2f64.powf((midi + vibrato - 69.0) / 12.0)));
            for (f, hz) in [&mut *f1, &mut *f2, &mut *f3].into_iter().zip(formants) {
                f.push(held(hz * (1.0 + 0.05 * jitter.next())));
            }
            h1h2.push(held(midi - 60.0 + 3.0 * jitter.next()));
            loudness.push(if voiced { -20.0 } else { -60.0 } + 6.0 * jitter.next() as f32);
            for (curve, middle) in [(&mut *ring, -18.0), (&mut *tilt, -14.0), (&mut *cpp, 14.0)] {
                curve.push(middle + 4.0 * jitter.next() as f32);
            }
            m.active.push(u8::from(voiced));
        }
    }
    let voiced: Vec<bool> = m.active.iter().map(|&active| active == 1).collect();
    m.steady = Some(steady_frames(&voiced, 4));
    m
}

fn spectrogram(max_hz: f64) -> Spectrogram {
    let hop = HOP * column_stride((HOUR_MS / 1000 * RATE / HOP) as usize) as i64;
    let frames = ((HOUR_MS / 1000 * RATE - 2048) / hop + 1) as usize;
    let bins = (max_hz * 2048.0 / RATE as f64) as usize;
    let mut jitter = Jitter(0x2545_F491_4F6C_DD1D);
    let db: Vec<f32> = (0..frames * bins)
        .map(|_| -60.0 + 30.0 * jitter.next() as f32)
        .collect();
    Spectrogram {
        frames,
        bins,
        max_hz,
        sample_rate: RATE,
        fft_size: 2048,
        hop,
        loudest: db.iter().map(|&db| level_code(db)).collect(),
        db,
        min_db: -90.0,
        max_db: 0.0,
    }
}

/// Every take's analysis: an hour's singing.
struct AnHour;

/// What an hour's take is analysed as, made once.
static ANALYSED: LazyLock<TakeAnalysisBundle> = LazyLock::new(|| {
    let (spectrogram, metrics) = (spectrogram(5000.0), metrics());
    TakeAnalysisBundle {
        ltas: Some(Arc::new(compute_ltas(&spectrogram, Some(&metrics)))),
        profile: Some(Arc::new(analyze_voice_profile(
            &metrics,
            VoiceProfileOptions::default(),
        ))),
        spectrogram: Some(Arc::new(spectrogram)),
        metrics: Some(Arc::new(metrics)),
    }
});

impl SpectrogramAnalyses for AnHour {
    fn compute_from_file(
        &self,
        _: &str,
        params: AnalysisParams,
        _: Option<&dyn Fn() -> bool>,
    ) -> std::io::Result<Option<Arc<Spectrogram>>> {
        Ok(Some(Arc::new(spectrogram(params.max_hz))))
    }

    fn compute_metrics_from_file(
        &self,
        _: &str,
        _: AnalysisParams,
        _: Option<&dyn Fn() -> bool>,
    ) -> std::io::Result<Option<Arc<VoiceMetrics>>> {
        Ok(ANALYSED.metrics.clone())
    }

    fn compute_both_from_file(
        &self,
        _: &str,
        _: AnalysisParams,
        _: Option<&dyn Fn() -> bool>,
    ) -> std::io::Result<Option<TakeAnalysisBundle>> {
        Ok(Some(ANALYSED.clone()))
    }
}

/// A song an hour long: a take with a note and a technique every nine
/// seconds, a backing, and a line of lyrics every nine.
fn song() -> SongPractice {
    let mut jitter = Jitter(1);
    let mut peaks = || {
        (0..1000)
            .map(|_| 0.5 + 0.5 * jitter.next())
            .collect::<Vec<_>>()
    };
    let mut t1 = take("t1", "Take 1").with_audio("/pool/t1.wav", 0, HOUR_MS, peaks());
    t1.fx = Some(TrackFx {
        eq_on: true,
        ..TrackFx::flat()
    });
    for i in 0..400 {
        let position_ms = i * 9_000;
        let end_ms = (i % 2 == 0).then_some(position_ms + 4_000);
        t1.notes.push(PracticeNote {
            id: format!("n{i}"),
            position_ms,
            end_ms,
            content: format!("Breathe before line {i}"),
            created_at: at(),
            updated_at: at(),
        });
        t1.technique_markers.push(TechniqueMarker {
            id: format!("m{i}"),
            position_ms,
            end_ms,
            technique_id: "twang".into(),
            technique_name: "Twang".into(),
            created_at: at(),
            updated_at: at(),
        });
    }
    SongPractice {
        accompaniment: Some(Arc::new(backing().with_audio(
            "/pool/acc.wav",
            0,
            HOUR_MS,
            peaks(),
        ))),
        lyrics: (0..400)
            .map(|i| LyricLine::new(format!("The line number {i} of the song"), Some(i * 9_000)))
            .collect(),
        timeline_duration_ms: HOUR_MS,
        ..practice(vec![t1])
    }
}

fn an_hour() -> Harness {
    an_hour_of(song())
}

fn an_hour_of(song: SongPractice) -> Harness {
    let mut h = Harness::open(Setup {
        practice: song,
        analyzer: Some(Arc::new(AnHour)),
        ..Setup::default()
    });
    h.send(at_rest::row(track_row::Message::Select));
    h.settle();
    h
}

fn lane(h: &mut Harness, lane: AnalysisLane, shown: bool) {
    if h.vm().analysis().lanes_for("t1").contains(&lane) != shown {
        h.send(Message::Lanes {
            track_id: "t1".into(),
            message: analysis_lanes::Message::ToggleLane {
                track_id: "t1".into(),
                lane,
            },
        });
        h.settle();
    }
}

fn zoom(h: &mut Harness, factor: f64) {
    h.send(Message::ZoomView {
        factor,
        anchor: 0.4,
    });
    h.settle();
}

/// Takes the page through a zoom from the whole hour to a second and back,
/// a pan at each step, `look`ing at each.
fn through_the_zoom(
    h: &mut Harness,
    steps: usize,
    mut look: impl FnMut(&mut Harness, &'static str),
) {
    let step = (1.0 / 3600f64).powf(1.0 / steps as f64);
    for i in 1..=steps {
        zoom(h, step);
        look(h, "3 zoomed in");
        let span = HOUR_MS as f64 * step.powi(i as i32);
        h.send(Message::PanView((span * 0.2) as i64));
        h.settle();
        look(h, "4 panned");
    }
    zoom(h, 3600.0);
    look(h, "5 zoomed out");
}

/// Takes the page through every lane and tab, one at a time, `look`ing at
/// each. (Not the vocal tract: it shows a moment, and its track of an hour is
/// long in the making.)
fn through_the_lanes_and_tabs(h: &mut Harness, mut look: impl FnMut(&mut Harness, String)) {
    h.send(Message::Dock(bottom_dock::Message::ToggleDock));
    h.settle();
    for tab in [RightTab::Notes, RightTab::Techniques, RightTab::Lyrics] {
        h.send(Message::Lyrics(lyrics_panel::Message::SetRightTab(tab)));
        h.settle();
        look(h, format!("the clips, {tab:?}"));
    }
    h.send(at_rest::row(track_row::Message::ToggleExpand));
    h.settle();
    for shown in AnalysisLane::ALL {
        for each in AnalysisLane::ALL {
            lane(h, each, each == shown);
        }
        look(h, format!("the {shown:?} lane"));
    }
    h.send(at_rest::row(track_row::Message::ToggleExpand));
    h.settle();
    for tab in DockTab::ALL {
        if tab == DockTab::VocalTract {
            continue;
        }
        h.send(Message::Dock(bottom_dock::Message::ShowDockTab(tab)));
        h.settle();
        look(h, format!("the {tab:?} tab"));
    }
}

/// The time a shape takes to draw grows with its points, for some with their
/// square: an hour's loudness froze the window for a minute, its timbre,
/// pitch and formants for a tenth of a second and more, at each step of a
/// zoom and each size of the window. A curve has a few points to each its
/// pixels can show (`painter::CURVE_STEP`), however long the take.
#[test]
fn an_hours_curves_have_a_few_points_to_each_across_and_no_more() {
    let size = Size::new(1440.0, 900.0);
    let mut frames = Frames::in_software(size);
    let at = Instant::now();
    let mut h = an_hour();
    through_the_lanes_and_tabs(&mut h, |h, what| {
        for zoomed in [1.0, 0.1] {
            zoom(h, zoomed);
            frames.record(h.screen.view(), at);
            let points = points_drawn(&mut frames);
            let (most, all) = (
                points.iter().max().unwrap_or(&0),
                points.iter().sum::<usize>(),
            );
            let across = size.width as usize;
            assert!(*most <= 20 * across, "{what}: {most} points in one path");
            assert!(all <= 64 * across, "{what}: {all} points in all");
        }
        zoom(h, 10.0);
    });
}

/// Zoomed in, the picture went in steps of a fifth of a second.
#[test]
fn an_hours_spectrogram_is_drawn_from_its_own_columns_wherever_it_is_zoomed_into() {
    // The take begins a while into the song.
    const START: i64 = 600_000;
    let mut song = song();
    let whole = take("t1", "Take 1");
    song.vocal_tracks = vec![Arc::new(whole.with_audio(
        "/pool/t1.wav",
        START,
        HOUR_MS,
        vec![],
    ))];
    let mut h = an_hour_of(song);
    h.send(at_rest::row(track_row::Message::ToggleExpand));
    lane(&mut h, AnalysisLane::Spectrogram, true);
    h.settle();
    let spec = Arc::clone(ANALYSED.spectrogram.as_ref().expect("analysed"));
    let mut close = 0;
    through_the_zoom(&mut h, 12, |h, step| {
        let (from, span) = h
            .vm()
            .with_playback(|p, h| (p.view_start_ms(h), p.view_span_ms(h)));
        let part = h.screen.lane_images["t1"].part();
        // Of five minutes the image of the whole has a column to each pixel.
        if span > 300_000 {
            assert!(step != "5 zoomed out" || part.is_none());
            return;
        }
        let [first, last] =
            [from, from + span].map(|ms| spec.frame_at_time((ms - START) as f64 / 1000.0));
        let part = part.expect("a part");
        assert!(part.start <= first && last < part.end, "{step} {span}");
        close += 1;
    });
    assert!(close >= 16, "{close}");
}

/// How long the page's frames take over an hour's take, lane by lane and tab
/// by tab: what the interface's own thread does of each (the page built, laid
/// out and drawn, its shapes cut into triangles for the Mac's renderer), and
/// how much of it is the page's (the software renderer cuts nothing).
#[test]
#[ignore = "manual measurement in a release build; prints, run alone"]
fn measure_the_frames_of_an_hour() {
    let sizes = [1440.0, 1700.0, 2560.0].map(|w: f32| Size::new(w, (w * 0.6).round()));
    let mut windows = [
        ("a Mac's", Frames::on_a_gpu(sizes[2])),
        ("the page's own", Some(Frames::in_software(sizes[2]))),
    ];
    let mut h = an_hour();
    let start = Instant::now();
    let mut n = 0;
    let mut measure = |h: &mut Harness, what: &str| {
        for (whose, window) in &mut windows {
            let Some(frames) = window else {
                continue;
            };
            // Each frame at its quickest of a few passes: the time it waited
            // for a processor is the machine's. (But the very first, which
            // works out what is kept for all that follow.)
            let mut first = None;
            let mut quickest: Vec<(&str, f64)> = Vec::new();
            for pass in 0..4 {
                let mut i = 0;
                let mut time = |frames: &mut Frames, h: &Harness, step: &'static str| {
                    n += 1;
                    let began = Instant::now();
                    frames.record(h.screen.view(), start + n * Duration::from_millis(16));
                    let ms = began.elapsed().as_secs_f64() * 1000.0;
                    match quickest.get_mut(i) {
                        Some((_, quickest)) => *quickest = quickest.min(ms),
                        None => quickest.push((step, ms)),
                    }
                    i += 1;
                    first.get_or_insert(ms);
                };
                for size in sizes {
                    for by in 0..4 {
                        let size = Size::new(size.width - by as f32 * 7.0, size.height);
                        frames.resize(size, 1.0);
                        let step = if by == 0 { "1 opened" } else { "2 resized" };
                        time(frames, h, step);
                    }
                    through_the_zoom(h, 12, |h, step| time(frames, h, step));
                }
                assert!(pass == 0 || i == quickest.len());
            }
            let mut slowest = std::collections::BTreeMap::<&str, f64>::new();
            for (step, ms) in quickest {
                let slowest = slowest.entry(step).or_default();
                *slowest = slowest.max(ms);
            }
            let first = first.unwrap_or_default();
            println!("{what:26} {whose:15} first {first:.1}, {slowest:.1?}");
        }
    };
    through_the_lanes_and_tabs(&mut h, |h, what| measure(h, &what));
}
