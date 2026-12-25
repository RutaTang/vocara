//! Port of `ui/core/widgets/spectrogram_painter.dart`: the take spectrogram
//! image (pixels, the column cap, the shared render cache and the widget that
//! places it on the time axis), the live spectrogram's incremental raster,
//! and the analysis overlays — frequency grid, power spectrum, formant and F0
//! tracks (take and live) and the vowel chart.
//!
//! The painters read the analysis models (`vocara_model::models::spectrogram`
//! and `voice_metrics`) through two narrow traits, [`SpectrogramData`] and
//! [`FormantTracks`], holding exactly the fields they draw; frame times come
//! from the models' own [`AnalysisFraming`].

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use iced::alignment::Vertical;
use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke};
use iced::widget::image::{FilterMethod, Handle};
use iced::widget::{canvas as canvas_widget, Space};
use iced::{
    mouse, Color, Element, Length, Pixels, Point, Rectangle, Renderer, Size, Task, Theme, Vector,
};

use super::painter::{draw_dots, merged_dots, Dot, KeyedCache, Same};
use crate::ui::core::scale_factor::scale_factor;
use crate::ui::core::theme::{alpha, Studio};

// ------------------------------------------------------------- model seam

pub use vocara_model::models::spectrogram::AnalysisFraming;
use vocara_model::models::spectrogram::{code_level, is_silent, Spectrogram};
use vocara_model::models::voice_metrics::VoiceMetrics;
use vocara_model::util::dart_num::clamp_f64;

/// What the spectrogram painters read of a [`Spectrogram`]: a
/// [`frames`](AnalysisFraming::frames) × [`bins`](Self::bins) grid of dB
/// values, row-major (`db[frame * bins + bin]`), and its peak. A long take's,
/// of which not every frame is kept, has the loudest of them all beside
/// ([`Spectrogram::loudest`], empty otherwise).
pub trait SpectrogramData: AnalysisFraming + Send + Sync {
    fn bins(&self) -> usize;
    fn db(&self) -> &[f32];
    fn loudest(&self) -> &[u8];
    fn max_db(&self) -> f64;
}

impl SpectrogramData for Spectrogram {
    fn bins(&self) -> usize {
        self.bins
    }
    fn db(&self) -> &[f32] {
        &self.db
    }
    fn loudest(&self) -> &[u8] {
        &self.loudest
    }
    fn max_db(&self) -> f64 {
        self.max_db
    }
}

/// What the formant overlay reads of a [`VoiceMetrics`]: the F0 and F1–F3
/// curves, one value per frame (Hz; NaN or ≤ 0 where unvoiced).
pub trait FormantTracks: AnalysisFraming + Send + Sync {
    fn f0(&self) -> &[f32];
    fn f1(&self) -> &[f32];
    fn f2(&self) -> &[f32];
    fn f3(&self) -> &[f32];
}

impl FormantTracks for VoiceMetrics {
    fn f0(&self) -> &[f32] {
        &self.f0
    }
    fn f1(&self) -> &[f32] {
        &self.f1
    }
    fn f2(&self) -> &[f32] {
        &self.f2
    }
    fn f3(&self) -> &[f32] {
        &self.f3
    }
}

// ------------------------------------------------------------------ colours

/// Colors for the first three formants (F1 blue, F2 green, F3 amber, the
/// Estill Voiceprint convention) in the design's muted track colours
/// (`DESIGN.md`): periwinkle, sage and ochre, of one lightness.
pub const FORMANT_COLORS: [Color; 3] = [
    Studio::TRACK_PERIWINKLE,
    Studio::TRACK_SAGE,
    Studio::TRACK_OCHRE,
];

/// The F0 (pitch) overlay color — the primary text white, distinct from the
/// formants.
pub const F0_COLOR: Color = Studio::TEXT_PRIMARY;

/// The power spectrum's filled area: a neutral wash.
pub const SPECTRUM_FILL: Color = Color::from_rgba(0.655, 0.655, 0.702, 0.22);

/// The power spectrum's smoothed envelope: the neutral data line.
pub const SPECTRUM_ENVELOPE: Color = Color::from_rgb8(0xC4, 0xC4, 0xCE);

/// The singer's-formant band (2.6–3.8 kHz) shaded on the spectra: a faint
/// ochre (the band F3 and the ring cluster sit in).
pub const SINGERS_FORMANT_BAND: Color = Color::from_rgba(0.788, 0.643, 0.431, 0.10);

/// For the 2048-pt Hanning STFT used app-wide, a full-scale tone reads ~54 dB
/// (20·log10(fftSize/4)). The color ceiling is clamped to at least this so an
/// idle/near-silent input keeps its noise floor dark instead of being
/// stretched to full brightness; once there's real voice the peak rises above
/// it and the scale tracks the signal normally. Fixes the "all bright until
/// you speak" live startup artifact.
pub const MIN_CEIL_DB: f64 = 48.0;

/// Heat colormap stops (the well -> indigo -> plum -> muted coral -> muted
/// amber -> warm white): from the plot wells' `WELL`, muted to sit with the
/// design's track and status colours rather than glare.
const STOPS: [[u8; 3]; 6] = [
    [15, 15, 18],
    [32, 28, 58],
    [88, 46, 106],
    [190, 96, 104],
    [228, 166, 108],
    [244, 234, 218],
];

/// Writes the heat color for `t` ∈ [0, 1] at `px[idx..idx + 4]`.
fn heat(t: f64, px: &mut [u8], idx: usize) {
    let n = STOPS.len() - 1;
    // A NON-FINITE t fails BOTH comparisons of the clamp and would reach
    // `floor()` as NaN, which threw in Dart and took the whole dock down. Map
    // it to the bottom of the scale — the "nothing measurable here" colour,
    // which is what an unusable bin should look like.
    let clamped = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let scaled = clamped * n as f64;
    let mut i = scaled.floor() as usize;
    if i >= n {
        i = n - 1;
    }
    let f = scaled - i as f64;
    let (a, b) = (STOPS[i], STOPS[i + 1]);
    for ch in 0..3 {
        let (a, b) = (f64::from(a[ch]), f64::from(b[ch]));
        px[idx + ch] = (a + (b - a) * f).round() as u8;
    }
    px[idx + 3] = 255;
}

// ------------------------------------------------------------ take image

/// The widest take spectrogram image, in columns. One column per analysis
/// frame is ~94 a second, so a take past ~3 minutes is wider than a GPU
/// texture holds (16384 on the Macs this runs on), and the engine then
/// scales the decoded image to fit — which cut a 10-minute take's 215
/// frequency rows to 62 and dropped frames to a plain linear resample.
/// Longer takes are max-pooled to this many columns instead: every frequency
/// row stays, and the loudest frame of each group survives.
pub const MAX_SPECTROGRAM_IMAGE_COLUMNS: usize = 16384;

/// RGBA pixels and their size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pixels8 {
    pub pixels: Vec<u8>,
    pub width: usize,
    pub height: usize,
}

/// The RGBA pixels of `s` as an image (low frequency at the bottom),
/// auto-scaled to a `dynamic_range_db` window below the peak (72 dB in the
/// app): one column per frame, or — past `max_columns` frames —
/// `max_columns` columns, column `c` holding the per-bin maximum of frames
/// `[c·frames/w, (c+1)·frames/w)`, so each still covers an equal share of the
/// take. Pure, so it runs on a worker thread; `s` must be non-empty.
pub fn spectrogram_pixels(
    s: &dyn SpectrogramData,
    dynamic_range_db: f64,
    max_columns: usize,
) -> Pixels8 {
    part_pixels(s, 0..s.frames(), dynamic_range_db, max_columns)
}

/// [`spectrogram_pixels`] of the frames of `part` alone, in the colours the
/// whole take has.
fn part_pixels(
    s: &dyn SpectrogramData,
    part: Range<usize>,
    dynamic_range_db: f64,
    max_columns: usize,
) -> Pixels8 {
    let (first, frames) = (part.start, part.len());
    let h = s.bins();
    let (db, loudest) = (s.db(), s.loudest());
    let level = |cell: usize| match loudest.get(cell) {
        Some(&code) => code_level(code),
        None => f64::from(db[cell]),
    };
    let w = if frames <= max_columns {
        frames
    } else {
        max_columns
    };
    let mut pixels = vec![0u8; w * h * 4];
    // A non-finite peak would make ceil, floor and range all NaN, so every
    // bin would come out non-finite rather than just the offending ones.
    let peak = if s.max_db().is_finite() {
        s.max_db()
    } else {
        MIN_CEIL_DB
    };
    let ceil = if peak < MIN_CEIL_DB {
        MIN_CEIL_DB
    } else {
        peak
    };
    let floor = ceil - dynamic_range_db;
    let range = if ceil - floor <= 0.0 {
        1.0
    } else {
        ceil - floor
    };

    if w == frames {
        for f in 0..w {
            let base = (first + f) * h;
            for b in 0..h {
                let t = (level(base + b) - floor) / range;
                let idx = ((h - 1 - b) * w + f) * 4; // flip: low freq at bottom
                heat(t, &mut pixels, idx);
            }
        }
        return Pixels8 {
            pixels,
            width: w,
            height: h,
        };
    }

    // Max-pool. A NaN bin loses every comparison, so a group of only NaN
    // stays at -infinity — non-finite, which `heat` paints like the NaN.
    let mut max_db = vec![f64::NEG_INFINITY; h];
    for c in 0..w {
        max_db.fill(f64::NEG_INFINITY);
        let last = (c + 1) * frames / w;
        for f in c * frames / w..last {
            let base = (first + f) * h;
            for (b, m) in max_db.iter_mut().enumerate() {
                let v = level(base + b);
                if v > *m {
                    *m = v;
                }
            }
        }
        for (b, m) in max_db.iter().enumerate() {
            heat((m - floor) / range, &mut pixels, ((h - 1 - b) * w + c) * 4);
        }
    }
    Pixels8 {
        pixels,
        width: w,
        height: h,
    }
}

/// Decodes `width` × `height` RGBA `pixels` into an image handle. A
/// zero-size image becomes a 1 × 1 transparent placeholder (Flutter's
/// decoder never completed on a zero-size buffer; iced's is as unhappy).
pub fn decode_rgba_image(pixels: Vec<u8>, width: usize, height: usize) -> Handle {
    if width == 0 || height == 0 {
        return Handle::from_rgba(1, 1, vec![0u8; 4]);
    }
    Handle::from_rgba(width as u32, height as u32, pixels)
}

/// The frames of `s` a pixel of the screen may stand for without a sound
/// being skipped. A renderer reads the two columns nearest to each pixel, and
/// one as short as a click is loud in two frames in a row at least (their
/// windows overlap by three quarters); in a long take's, each the loudest of
/// several, it may be in one alone.
fn frames_per_pixel(s: &dyn SpectrogramData) -> usize {
    if s.loudest().is_empty() {
        2
    } else {
        1
    }
}

/// The bytes from which on `iced_wgpu` takes a few frames to have an image
/// (`MAX_SYNC_SIZE` in its `image/cache.rs`); a smaller one it has at once.
const LOADED_LATER: usize = 2 * 1024 * 1024;

/// An image of a spectrogram's frames, and the same at ever smaller widths,
/// for where it is drawn smaller than it is. Of an image several times as
/// wide as its place a renderer skips most columns, and a 30 ms sound in a
/// ten-minute take came and went with the width of the window. A column of a
/// narrower image is the loudest of those it stands for, so one with no more
/// columns than the pixels it is drawn on shows them all.
#[derive(Debug, Clone)]
pub struct ImageWidths {
    /// The pixels of the screen from which on the full image skips nothing.
    enough: usize,
    /// The images and the columns of each: the full one, then of half as
    /// many, and half of those, to a single one.
    images: Arc<[(usize, Handle)]>,
    /// The bytes of a column.
    column: usize,
}

impl ImageWidths {
    /// `px`, of `frames` frames of `s`, and what is narrower. The widths that
    /// would do only where the full one does are left out.
    fn new(px: Pixels8, frames: usize, s: &dyn SpectrogramData) -> Self {
        let enough = frames.div_ceil(frames_per_pixel(s));
        let column = px.height * 4;
        let mut widths = vec![px];
        let mut width = widths[0].width / 2;
        while width > 0 && column > 0 {
            if width + 1 < enough {
                // Of one with a whole number of columns to each of its own,
                // which holds the same shares: the narrowest is the quickest.
                let whole = widths.iter().rfind(|px| px.width.is_multiple_of(width));
                widths.push(narrowed(whole.unwrap_or(&widths[0]), width));
            }
            width /= 2;
        }
        let decode = |px: Pixels8| (px.width, decode_rgba_image(px.pixels, px.width, px.height));
        Self {
            enough,
            images: widths.into_iter().map(decode).collect(),
            column,
        }
    }

    /// The image with all the columns there are.
    pub fn full(&self) -> &Handle {
        &self.images[0].1
    }

    /// Which of the images to draw on `across` pixels of the screen: the
    /// widest that has none of its columns skipped there.
    fn fitting(&self, across: f64) -> usize {
        if across >= self.enough as f64 {
            return 0;
        }
        self.images
            .iter()
            .position(|(columns, _)| *columns as f64 <= across)
            .unwrap_or(self.images.len() - 1)
    }

    /// What to draw under the image `fitting`, the lowest first, until the
    /// renderer has it: the next narrower one, which it has from just before
    /// where the image grows, and one it has at once.
    fn meanwhile(&self, fitting: usize) -> impl Iterator<Item = usize> {
        let later = |i: usize| self.images[i].0 * self.column >= LOADED_LATER;
        let at_once = (fitting..self.images.len()).find(|&i| !later(i));
        let next = (later(fitting) && fitting + 1 < self.images.len()).then_some(fitting + 1);
        let at_once = at_once.filter(|&i| i != fitting && Some(i) != next);
        at_once.into_iter().chain(next)
    }
}

/// `px` at `width` columns, fewer than it has: each the brightest of an equal
/// share of them, row by row. Of two colours of the heat map the one with more
/// red is the louder one's, and of two with as much red the one with more
/// green.
fn narrowed(px: &Pixels8, width: usize) -> Pixels8 {
    let mut pixels = Vec::with_capacity(width * px.height * 4);
    for row in px.pixels.as_chunks::<4>().0.chunks_exact(px.width) {
        for c in 0..width {
            let share = &row[c * px.width / width..(c + 1) * px.width / width];
            let brightest = share.iter().map(|rgba| u32::from_be_bytes(*rgba)).max();
            pixels.extend(brightest.unwrap_or(0).to_be_bytes());
        }
    }
    Pixels8 {
        pixels,
        width,
        height: px.height,
    }
}

/// Renders a spectrogram to an image (low frequency at the bottom),
/// auto-scaled to a 72 dB window below the peak, at most
/// [`MAX_SPECTROGRAM_IMAGE_COLUMNS`] wide, and to the narrower ones it is
/// drawn small from. An empty spectrogram (a not-yet-analysed or silent
/// take) renders a 1 × 1 transparent placeholder. A colour lookup per bin per
/// frame — ~12M for a 10-minute take — so call it off the UI thread.
pub fn render_spectrogram_image(s: &dyn SpectrogramData) -> ImageWidths {
    let px = if s.frames() == 0 || s.bins() == 0 {
        Pixels8 {
            pixels: Vec::new(),
            width: 0,
            height: 0,
        }
    } else {
        spectrogram_pixels(s, 72.0, MAX_SPECTROGRAM_IMAGE_COLUMNS)
    };
    ImageWidths::new(px, s.frames(), s)
}

/// How many rendered take images the cache keeps its own handle on.
const SPECTROGRAM_IMAGE_CACHE_SIZE: usize = 4;

type SharedRender = Arc<OnceLock<ImageWidths>>;

/// The most recently requested renders, oldest first, keyed WEAKLY by
/// spectrogram identity: the analysis cache owns a spectrogram's lifetime
/// under its byte budget, and a strong key here kept every recently shown one
/// (tens to hundreds of MB each) resident after the cache let it go — and
/// after the practice was closed.
static RECENT_IMAGES: Mutex<Vec<(Weak<dyn SpectrogramData>, SharedRender)>> =
    Mutex::new(Vec::new());

/// `s`'s rendered image (see [`render_spectrogram_image`]), shared with every
/// other caller for the same spectrogram (analyses are never mutated; a new
/// one is a new `Arc`): the dock tab and the take's inline lane show the same
/// one, and switching tabs or folding a lane open does not render it again. Blocks while rendering, so call it off the UI
/// thread; concurrent callers for the same spectrogram wait for the one
/// render. Handles already given out stay valid after the cache lets its own
/// go.
pub fn spectrogram_image_for<S: SpectrogramData + 'static>(s: &Arc<S>) -> ImageWidths {
    let s: Arc<dyn SpectrogramData> = s.clone();
    cached_image(&s)
}

/// [`spectrogram_image_for`] on a type-erased spectrogram (the same
/// allocation, so the same identity).
fn cached_image(s: &Arc<dyn SpectrogramData>) -> ImageWidths {
    let shared = {
        let mut recent = RECENT_IMAGES.lock().unwrap_or_else(|e| e.into_inner());
        // A dead key cannot match: its address may be a new spectrogram's.
        let key = Arc::downgrade(s);
        let found = recent
            .iter()
            .position(|(k, _)| k.strong_count() > 0 && Weak::ptr_eq(k, &key));
        let shared = match found {
            Some(i) => recent.remove(i).1,
            None => Arc::new(OnceLock::new()),
        };
        recent.push((key, Arc::clone(&shared))); // most recently used
        while recent.len() > SPECTROGRAM_IMAGE_CACHE_SIZE {
            // Handles already cloned off it stay valid: an image's memory
            // goes with its last handle.
            recent.remove(0);
        }
        shared
    };
    // Rendered outside the lock. A render that panics leaves the cell empty,
    // so the next caller tries again (a failed render isn't kept).
    shared
        .get_or_init(|| render_spectrogram_image(s.as_ref()))
        .clone()
}

/// Lets go of the cache's own image handles when the screen that showed
/// them closes (the song workspace, the technique page). Their spectrograms
/// go with that screen's analyses, so no lookup could reach them again, yet
/// up to four textures (~14 MB each for a 3-minute take) stayed resident
/// until as many newer takes were rendered. An image still on screen keeps
/// its own handle; one asked for again renders afresh.
pub fn release_spectrogram_images() {
    RECENT_IMAGES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

/// Where a spectrogram's image goes in a `size` box spanning
/// `timeline_duration_ms` of the spectrogram's own time from its left edge:
/// over its frames' cells only (`cell_start(0)` to `cell_end(frames - 1)`),
/// so every column sits over the moment its window is centred on — the same
/// mapping the overlays, the playhead and a seek use. Stretching the image
/// over the whole box instead spreads the columns over the take's full
/// length, off the time axis. A max-pooled image spans the same cells:
/// pooled column c covers frames [c·frames/w, (c+1)·frames/w), exactly its
/// share of that extent. `None` when there is nothing to place.
pub fn spectrogram_image_rect(
    s: &dyn SpectrogramData,
    timeline_duration_ms: i64,
    size: Size,
) -> Option<Rectangle> {
    part_rect(s, &(0..s.frames()), timeline_duration_ms, size)
}

/// [`spectrogram_image_rect`] of an image of the frames of `part`.
fn part_rect(
    s: &dyn SpectrogramData,
    part: &Range<usize>,
    timeline_duration_ms: i64,
    size: Size,
) -> Option<Rectangle> {
    if part.is_empty() || timeline_duration_ms <= 0 {
        return None;
    }
    let dur = timeline_duration_ms as f64;
    let start = s.cell_start(part.start as i64) * 1000.0 / dur;
    let end = s.cell_end(part.end as i64 - 1) * 1000.0 / dur;
    let w = f64::from(size.width);
    Some(Rectangle::new(
        Point::new((start * w) as f32, 0.0),
        Size::new(((end - start) * w) as f32, size.height),
    ))
}

/// `SpectrogramImage`: renders a spectrogram's image off the UI thread and
/// shows it on its time axis (see [`spectrogram_image_rect`]). The screen
/// owns one per place it shows a spectrogram, calls [`show`](Self::show)
/// with the spectrogram it should show (every view, or when it changes),
/// runs the returned request as a task and hands the result to
/// [`rendered`](Self::rendered). Where it shows a part of the spectrogram
/// large, it calls [`show_part`](Self::show_part) then, in the same way.
#[derive(Default)]
pub struct SpectrogramImage {
    spectrogram: Option<Arc<dyn SpectrogramData>>,
    image: Option<ImageWidths>,
    /// The parts drawn a column to each frame over the image, the newest
    /// last. The one before stays under it: a renderer may take a few frames
    /// to have the new one, and the part would blur for as long.
    parts: Vec<Part>,
    /// A part is being rendered.
    rendering_part: bool,
    generation: u64,
}

/// A part of a spectrogram, a column to each of its `frames`.
struct Part {
    frames: Range<usize>,
    /// `None` where its render failed.
    image: Option<ImageWidths>,
}

/// A render [`SpectrogramImage::show`] or [`SpectrogramImage::show_part`]
/// asked for.
pub struct RenderRequest {
    generation: u64,
    spectrogram: Arc<dyn SpectrogramData>,
    /// The frames of a part; `None` for the whole.
    part: Option<Range<usize>>,
}

/// A finished render, for [`SpectrogramImage::rendered`]. `image` is `None`
/// when the render failed: nothing to show, and a later show renders again.
#[derive(Debug, Clone)]
pub struct Rendered {
    generation: u64,
    part: Option<Range<usize>>,
    image: Option<ImageWidths>,
}

impl RenderRequest {
    /// Renders on the current thread (the whole through the shared cache).
    pub fn run(self) -> Rendered {
        let image = crate::util::run_caught::<_, ()>(|| {
            Ok(match &self.part {
                None => cached_image(&self.spectrogram),
                Some(part) => {
                    let px = part_pixels(self.spectrogram.as_ref(), part.clone(), 72.0, usize::MAX);
                    ImageWidths::new(px, part.len(), self.spectrogram.as_ref())
                }
            })
        })
        .ok();
        Rendered {
            generation: self.generation,
            part: self.part,
            image,
        }
    }

    /// Renders on a blocking thread and maps the result to a message.
    pub fn into_task<M: Send + 'static>(
        self,
        on_done: impl FnOnce(Rendered) -> M + Send + 'static,
    ) -> Task<M> {
        let (generation, part) = (self.generation, self.part.clone());
        Task::perform(crate::util::blocking(move || self.run()), move |joined| {
            on_done(joined.unwrap_or(Rendered {
                generation,
                part,
                image: None,
            }))
        })
    }
}

impl SpectrogramImage {
    pub fn new() -> Self {
        Self::default()
    }

    /// Shows `s`. A different spectrogram (by identity) drops the image on
    /// screen at once — the old take's image must not stand in meanwhile:
    /// it would sit over the NEW take's frames, under the new take's
    /// overlays, for as long as the render takes — and returns the render to
    /// run. The same one returns `None`.
    pub fn show<S: SpectrogramData + 'static>(&mut self, s: &Arc<S>) -> Option<RenderRequest> {
        let s: Arc<dyn SpectrogramData> = s.clone();
        if self
            .spectrogram
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &s))
        {
            return None;
        }
        *self = Self {
            spectrogram: Some(Arc::clone(&s)),
            generation: self.generation + 1,
            ..Self::default()
        };
        Some(RenderRequest {
            generation: self.generation,
            spectrogram: s,
            part: None,
        })
    }

    /// Shows the seconds `from` to `to` of the spectrogram in full: the image
    /// of a take past [`MAX_SPECTROGRAM_IMAGE_COLUMNS`] frames has several of
    /// them to a column, which zoomed in is a step of a fifth of a second in
    /// an hour's take, and of a part that is short enough every frame gets a
    /// column of its own. Returns the render to run, if there is one: of the
    /// part and as much again on both sides, so that few steps of a scroll
    /// ask for another. One runs at a time, over the image of the whole; so
    /// call it at every view.
    pub fn show_part(&mut self, from: f64, to: f64) -> Option<RenderRequest> {
        let s = self.spectrogram.as_ref()?;
        let frames = s.frames();
        if self.image.is_none() || frames <= MAX_SPECTROGRAM_IMAGE_COLUMNS {
            return None;
        }
        // The frames whose cells are in view.
        let shown = (s.frame_position(from) + 0.5).floor().max(0.0) as usize
            ..((s.frame_position(to) + 0.5).ceil().max(0.0) as usize).min(frames);
        let across = shown.len();
        if across == 0 {
            return None;
        }
        if 3 * across > MAX_SPECTROGRAM_IMAGE_COLUMNS {
            self.parts.clear();
            return None;
        }
        let widened =
            |by: usize| shown.start.saturating_sub(by)..shown.end.saturating_add(by).min(frames);
        let needed = widened(across / 4 + 1);
        let covered = self
            .parts
            .last()
            .is_some_and(|part| part.frames.start <= needed.start && needed.end <= part.frames.end);
        if covered || self.rendering_part {
            return None;
        }
        self.rendering_part = true;
        Some(RenderRequest {
            generation: self.generation,
            spectrogram: Arc::clone(s),
            part: Some(widened(across)),
        })
    }

    /// Lands a render. A stale one — a newer `show` started since (rapid
    /// take switches, whose renders don't necessarily complete in order) — is
    /// dropped: without the generation check an earlier render completing
    /// last would persistently show the wrong take.
    pub fn rendered(&mut self, done: Rendered) {
        if done.generation != self.generation {
            return;
        }
        match (done.part, done.image) {
            (None, Some(image)) => self.image = Some(image),
            (None, None) => {}
            // One that failed is kept too: it would be asked for again at
            // once, and fail again.
            (Some(frames), image) => {
                self.rendering_part = false;
                if self.parts.len() > 1 {
                    self.parts.remove(0);
                }
                self.parts.push(Part { frames, image });
            }
        }
    }

    /// The image on screen, if its render has landed.
    pub fn image(&self) -> Option<&Handle> {
        self.image.as_ref().map(ImageWidths::full)
    }

    /// The frames of the newest part that has a column to each.
    #[cfg(test)]
    pub fn part(&self) -> Option<Range<usize>> {
        self.parts.last().map(|part| part.frames.clone())
    }

    /// The image placed on a `timeline_duration_ms` axis filling the parent;
    /// nothing while it renders, for an empty spectrogram or with no axis.
    pub fn view<'a, M: 'a>(&self, timeline_duration_ms: i64) -> Element<'a, M> {
        match (&self.image, &self.spectrogram) {
            (Some(image), Some(s)) if s.frames() > 0 && timeline_duration_ms > 0 => {
                let whole = (0..s.frames(), image.clone());
                let parts = self
                    .parts
                    .iter()
                    .filter_map(|part| Some((part.frames.clone(), part.image.clone()?)));
                canvas_widget(SpectrogramImagePainter {
                    images: std::iter::once(whole).chain(parts).collect(),
                    spectrogram: Arc::clone(s),
                    timeline_duration_ms,
                })
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
            }
            _ => Space::new().width(Length::Fill).height(Length::Fill).into(),
        }
    }
}

struct SpectrogramImagePainter {
    /// The images and the frames each is of, one over the other: the whole,
    /// then its parts.
    images: Vec<(Range<usize>, ImageWidths)>,
    spectrogram: Arc<dyn SpectrogramData>,
    timeline_duration_ms: i64,
}

impl<M> canvas::Program<M> for SpectrogramImagePainter {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        for (i, (part, image)) in self.images.iter().enumerate() {
            let Some(dst) = part_rect(
                self.spectrogram.as_ref(),
                part,
                self.timeline_duration_ms,
                bounds.size(),
            ) else {
                continue;
            };
            let fitting = image.fitting(f64::from(dst.width) * f64::from(scale_factor()));
            // Under a part there is the whole.
            let meanwhile = (i == 0).then(|| image.meanwhile(fitting));
            for width in meanwhile.into_iter().flatten().chain([fitting]) {
                let (_, image) = &image.images[width];
                frame.draw_image(
                    dst,
                    canvas::Image::new(image.clone()).filter_method(FilterMethod::Linear),
                );
            }
        }
        vec![frame.into_geometry()]
    }
}

// ------------------------------------------------------------ live image

/// Brightness multiplier applied to unvoiced live columns — a voiceprint
/// should read dark when there is no voice, so room noise/breath that scrolls
/// by is pushed toward black instead of glowing at the auto-scaled floor.
const IDLE_COLUMN_DIM: f64 = 0.32;

/// The colour ceiling for a live window: its loudest bin, but at least
/// [`MIN_CEIL_DB`].
fn live_ceil(column_peaks: impl Iterator<Item = f64>) -> f64 {
    let mut ceil = -1e9;
    for v in column_peaks {
        if v > ceil {
            ceil = v;
        }
    }
    if ceil < MIN_CEIL_DB {
        MIN_CEIL_DB
    } else {
        ceil
    }
}

/// A live column's loudest bin (-1e9 when it has none).
fn column_peak(col: &[f32]) -> f64 {
    let mut peak = -1e9;
    for &v in col {
        let v = f64::from(v);
        if v > peak {
            peak = v;
        }
    }
    peak
}

/// Whether live column `f` is unvoiced (0 in `active`).
fn unvoiced(active: Option<&[u8]>, f: usize) -> bool {
    active.is_some_and(|a| f < a.len() && a[f] == 0)
}

/// Paints live column `col` into image column `x` of `pixels` (`w` wide,
/// one row per bin, low frequency at the bottom), dimmed when unvoiced.
#[allow(clippy::too_many_arguments)]
fn paint_live_column(
    pixels: &mut [u8],
    w: usize,
    bins: usize,
    x: usize,
    col: &[f32],
    unvoiced: bool,
    floor: f64,
    range: f64,
) {
    let dim = if unvoiced { IDLE_COLUMN_DIM } else { 1.0 };
    for (b, &v) in col[..bins].iter().enumerate() {
        let t = (f64::from(v) - floor) / range * dim;
        heat(t, pixels, ((bins - 1 - b) * w + x) * 4);
    }
}

/// One live spectrogram column: dB per bin.
pub type LiveColumn = Arc<[f32]>;

/// The RGBA pixels of a live window: `columns` (each `bins` long) oldest on
/// the left, auto-scaled below the peak (72 dB in the app), unvoiced columns
/// (0 in `active`) dimmed. `columns` must be non-empty.
pub fn live_columns_pixels<C: AsRef<[f32]>>(
    columns: &[C],
    bins: usize,
    dynamic_range_db: f64,
    active: Option<&[u8]>,
) -> Vec<u8> {
    let w = columns.len();
    let mut pixels = vec![0u8; w * bins * 4];
    let ceil = live_ceil(columns.iter().map(|c| column_peak(c.as_ref())));
    let floor = ceil - dynamic_range_db;
    let range = if ceil - floor <= 0.0 {
        1.0
    } else {
        ceil - floor
    };
    for (f, col) in columns.iter().enumerate() {
        paint_live_column(
            &mut pixels,
            w,
            bins,
            f,
            col.as_ref(),
            unvoiced(active, f),
            floor,
            range,
        );
    }
    pixels
}

/// Renders a live rolling window of dB `columns` (each `bins` long) to an
/// image, oldest column on the left (see [`live_columns_pixels`]). No
/// columns, or no bins, render the 1 × 1 placeholder (the two renderers
/// cannot disagree about it).
pub fn render_columns_image<C: AsRef<[f32]>>(
    columns: &[C],
    bins: usize,
    active: Option<&[u8]>,
) -> Handle {
    if columns.is_empty() || bins == 0 {
        return decode_rgba_image(Vec::new(), 0, 0);
    }
    decode_rgba_image(
        live_columns_pixels(columns, bins, 72.0, active),
        columns.len(),
        bins,
    )
}

/// [`live_columns_pixels`] for the live monitor's rolling window, kept up to
/// date incrementally. The window only ever gains columns on the right and
/// loses them on the left, and while its colour ceiling (its loudest bin)
/// holds, a column already on screen keeps its colours — so an update shifts
/// the previous pixels left and colours only the new columns, instead of the
/// whole window (720 × 215 bins) on every frame. When the ceiling moves, or
/// the window isn't a continuation of the last one, it repaints in full.
/// Either way the pixels are exactly [`live_columns_pixels`]'.
///
/// Columns are compared by identity (the monitor's columns are stable
/// buffers: a column is appended once and evicted once), as Dart compared the
/// `Float32List`s.
pub struct LiveColumnsRaster {
    dynamic_range_db: f64,
    columns: Vec<LiveColumn>,
    active: Option<Vec<u8>>,
    bins: usize,
    ceil: f64,
    pixels: Vec<u8>,
    /// Each column's loudest bin, computed once per column (keyed by the
    /// buffer's address; only the window's own columns, which `columns`
    /// keeps alive, are kept).
    peaks: HashMap<usize, f64>,
    /// How many columns the last update coloured (the rest were shifted).
    coloured: usize,
}

impl Default for LiveColumnsRaster {
    fn default() -> Self {
        Self::new(72.0)
    }
}

impl LiveColumnsRaster {
    pub fn new(dynamic_range_db: f64) -> Self {
        Self {
            dynamic_range_db,
            columns: Vec::new(),
            active: None,
            bins: 0,
            ceil: f64::NAN,
            pixels: Vec::new(),
            peaks: HashMap::new(),
            coloured: 0,
        }
    }

    /// How many columns the last [`update`](Self::update) coloured; the
    /// others it carried over from the previous pixels.
    pub fn coloured_columns(&self) -> usize {
        self.coloured
    }

    /// Pixels for `columns` (non-empty) as [`live_columns_pixels`] would
    /// paint them, in a buffer the caller owns.
    pub fn update(
        &mut self,
        columns: &[LiveColumn],
        bins: usize,
        active: Option<&[u8]>,
    ) -> Vec<u8> {
        let w = columns.len();
        let addr = |c: &LiveColumn| c.as_ptr() as usize;
        for c in columns {
            self.peaks.entry(addr(c)).or_insert_with(|| column_peak(c));
        }
        let ceil = live_ceil(columns.iter().map(|c| self.peaks[&addr(c)]));
        let floor = ceil - self.dynamic_range_db;
        let range = if ceil - floor <= 0.0 {
            1.0
        } else {
            ceil - floor
        };

        let kept = if bins == self.bins && ceil == self.ceil {
            self.continuation(columns, active)
        } else {
            None
        };
        let mut from = 0;
        let mut pixels = match kept {
            None => vec![0u8; w * bins * 4],
            Some((evicted, overlap)) => {
                // Shift the columns still on screen to the left edge, row by row.
                let old_w = self.columns.len();
                let mut pixels = if w == old_w {
                    std::mem::take(&mut self.pixels)
                } else {
                    vec![0u8; w * bins * 4]
                };
                for row in 0..bins {
                    let src = (row * old_w + evicted) * 4..(row * old_w + evicted + overlap) * 4;
                    let dst = row * w * 4;
                    if w == old_w {
                        pixels.copy_within(src, dst);
                    } else {
                        pixels[dst..dst + overlap * 4].copy_from_slice(&self.pixels[src]);
                    }
                }
                from = overlap;
                pixels
            }
        };
        for (f, col) in columns.iter().enumerate().skip(from) {
            paint_live_column(
                &mut pixels,
                w,
                bins,
                f,
                col,
                unvoiced(active, f),
                floor,
                range,
            );
        }
        self.coloured = w - from;

        self.columns = columns.to_vec();
        self.active = active.map(<[u8]>::to_vec);
        self.bins = bins;
        self.ceil = ceil;
        let live: std::collections::HashSet<usize> = self.columns.iter().map(addr).collect();
        self.peaks.retain(|k, _| live.contains(k));
        self.pixels = pixels;
        self.pixels.clone()
    }

    /// When `columns` continues the last window — its first columns are the
    /// last window's, from some point on, in order, with the same voicing —
    /// how many columns were evicted from the left and how many carry over.
    fn continuation(
        &self,
        columns: &[LiveColumn],
        active: Option<&[u8]>,
    ) -> Option<(usize, usize)> {
        let old = &self.columns;
        let first = columns.first()?;
        if old.is_empty() {
            return None;
        }
        let evicted = old.iter().position(|c| Arc::ptr_eq(c, first))?;
        let overlap = old.len() - evicted;
        if overlap > columns.len() {
            return None;
        }
        let old_active = self.active.as_deref();
        for i in 0..overlap {
            if !Arc::ptr_eq(&old[evicted + i], &columns[i]) {
                return None;
            }
            if unvoiced(old_active, evicted + i) != unvoiced(active, i) {
                return None;
            }
        }
        Some((evicted, overlap))
    }
}

// ------------------------------------------------------------- overlays

/// `FrequencyGridPainter`: horizontal frequency grid lines every kHz below
/// `max_hz`, and the Singer's Formant band (2.6–3.8 kHz by default) shaded,
/// drawn over the spectrogram.
#[derive(Debug, Clone)]
pub struct FrequencyGridPainter {
    pub max_hz: f64,
    pub singers_formant_low: f64,
    pub singers_formant_high: f64,
}

impl FrequencyGridPainter {
    pub fn new(max_hz: f64) -> Self {
        Self {
            max_hz,
            singers_formant_low: 2600.0,
            singers_formant_high: 3800.0,
        }
    }

    fn y(&self, hz: f64, height: f32) -> f32 {
        (f64::from(height) * (1.0 - hz / self.max_hz)) as f32
    }
}

impl<M> canvas::Program<M> for FrequencyGridPainter {
    type State = KeyedCache<[f64; 3]>;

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
            [
                self.max_hz,
                self.singers_formant_low,
                self.singers_formant_high,
            ],
            |frame| {
                let top = self.y(self.singers_formant_high, bounds.height);
                let bottom = self.y(self.singers_formant_low, bounds.height);
                frame.fill_rectangle(
                    Point::new(0.0, top),
                    Size::new(bounds.width, bottom - top),
                    SINGERS_FORMANT_BAND,
                );
                // Faint over the image (the grid's `GRID` would vanish into it).
                let line = Stroke::default()
                    .with_color(alpha(Studio::TEXT_PRIMARY, 0.07))
                    .with_width(1.0);
                let mut hz = 1000.0;
                while hz < self.max_hz {
                    let y = self.y(hz, bounds.height);
                    frame.stroke(
                        &Path::line(Point::new(0.0, y), Point::new(bounds.width, y)),
                        line,
                    );
                    hz += 1000.0;
                }
            },
        )]
    }
}

/// `PowerSpectrumPainter`: the instantaneous power spectrum (frequency X, dB
/// Y) of one column, with a smoothed formant envelope, the Singer's Formant
/// region shaded, and the estimated formants (`formants`, Hz) as labelled
/// markers. It auto-scales to its own column's peak so the envelope is
/// always visible; live input sets `min_ceil_db` so near-silence reads as a
/// low flat line instead of its noise floor stretched to fill the panel.
#[derive(Debug, Clone)]
pub struct PowerSpectrumPainter {
    pub column: Arc<[f32]>,
    pub bin_hz: f64,
    pub max_hz: f64,
    pub formants: Vec<f64>,
    pub dynamic_range_db: f64,
    pub min_ceil_db: Option<f64>,
}

/// The geometry [`PowerSpectrumPainter`] draws in a `size` box.
#[derive(Debug, Clone, PartialEq)]
pub struct PowerSpectrumShape {
    /// The Singer's Formant shading: left and right x.
    pub band: (f64, f64),
    /// The filled spectrum outline, closed along the bottom.
    pub area: Vec<(f64, f64)>,
    /// The ±6-bin moving-average envelope.
    pub envelope: Vec<(f64, f64)>,
    /// Formant markers: x and which formant (0 = F1).
    pub markers: Vec<(f64, usize)>,
}

impl PowerSpectrumPainter {
    pub fn new(column: Arc<[f32]>, bin_hz: f64, max_hz: f64) -> Self {
        Self {
            column,
            bin_hz,
            max_hz,
            formants: Vec::new(),
            dynamic_range_db: 78.0,
            min_ceil_db: None,
        }
    }

    /// The geometry in a `width` × `height` box; `None` for a column of
    /// nothing, and an empty one.
    pub fn shape(&self, width: f64, height: f64) -> Option<PowerSpectrumShape> {
        let column = &self.column;
        let n = column.len();
        if is_silent(column) {
            return None;
        }
        let mut ceil = -1e9;
        for &v in column.iter() {
            let v = f64::from(v);
            if v > ceil {
                ceil = v;
            }
        }
        if let Some(min) = self.min_ceil_db {
            if ceil < min {
                ceil = min;
            }
        }
        let floor = ceil - self.dynamic_range_db;
        let range = if ceil - floor <= 0.0 {
            1.0
        } else {
            ceil - floor
        };
        // Dart's clamp: a NaN bin (a take whose audio carried a non-finite
        // sample) reads as the top of the scale, where Rust's would stay NaN
        // and reach the path builder.
        let x = |bin: f64| clamp_f64(bin * self.bin_hz / self.max_hz, 0.0, 1.0) * width;
        let y = |db: f64| height * (1.0 - clamp_f64((db - floor) / range, 0.0, 1.0));

        let band = (
            x((2600.0 / self.bin_hz).round()),
            x((3800.0 / self.bin_hz).round()),
        );
        let mut area = vec![(0.0, height)];
        for (b, &v) in column.iter().enumerate() {
            area.push((x(b as f64), y(f64::from(v))));
        }
        area.push((x((n - 1) as f64), height));

        const HALF: i64 = 6;
        let envelope = (0..n as i64)
            .map(|b| {
                let mut sum = 0.0;
                let mut count = 0;
                for k in b - HALF..=b + HALF {
                    if k >= 0 && k < n as i64 {
                        sum += f64::from(column[k as usize]);
                        count += 1;
                    }
                }
                (x(b as f64), y(sum / f64::from(count)))
            })
            .collect();

        let markers = self
            .formants
            .iter()
            .take(3)
            .enumerate()
            .filter(|(_, hz)| !hz.is_nan() && **hz > 0.0)
            .map(|(i, hz)| ((hz / self.max_hz).clamp(0.0, 1.0) * width, i))
            .collect();
        Some(PowerSpectrumShape {
            band,
            area,
            envelope,
            markers,
        })
    }
}

fn polyline(points: &[(f64, f64)], close: bool) -> Path {
    Path::new(|b| {
        let mut it = points.iter();
        if let Some(&(x, y)) = it.next() {
            b.move_to(Point::new(x as f32, y as f32));
        }
        for &(x, y) in it {
            b.line_to(Point::new(x as f32, y as f32));
        }
        if close {
            b.close();
        }
    })
}

impl<M> canvas::Program<M> for PowerSpectrumPainter {
    /// Its column by what it holds: a view reads it anew.
    type State = KeyedCache<(Arc<[f32]>, [u64; 4], Vec<u64>)>;

    fn draw(
        &self,
        cache: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        // By their bits: a formant that was not found is no number, and
        // unlike itself.
        let key = (
            Arc::clone(&self.column),
            [
                self.bin_hz.to_bits(),
                self.max_hz.to_bits(),
                self.dynamic_range_db.to_bits(),
                self.min_ceil_db.unwrap_or(f64::NAN).to_bits(),
            ],
            self.formants.iter().map(|hz| hz.to_bits()).collect(),
        );
        vec![cache.draw(renderer, bounds.size(), key, |frame| {
            if let Some(shape) = self.shape(f64::from(bounds.width), f64::from(bounds.height)) {
                let (l, r) = shape.band;
                frame.fill_rectangle(
                    Point::new(l as f32, 0.0),
                    Size::new((r - l) as f32, bounds.height),
                    SINGERS_FORMANT_BAND,
                );
                frame.fill(&polyline(&shape.area, true), SPECTRUM_FILL);
                frame.stroke(
                    &polyline(&shape.envelope, false),
                    Stroke::default()
                        .with_color(SPECTRUM_ENVELOPE)
                        .with_width(1.2),
                );
                for (fx, i) in shape.markers {
                    let fx = fx as f32;
                    let color = FORMANT_COLORS[i];
                    frame.stroke(
                        &Path::line(Point::new(fx, 0.0), Point::new(fx, bounds.height)),
                        Stroke::default()
                            .with_color(alpha(color, 0.85))
                            .with_width(1.2),
                    );
                    // The marker's label: 10 px Inter medium in its colour
                    // (`DESIGN.md`'s axis size).
                    frame.fill_text(canvas::Text {
                        content: format!("F{}", i + 1),
                        position: Point::new(fx + 4.0, 4.0),
                        color,
                        size: Pixels(10.0),
                        line_height: crate::ui::core::text::NATURAL,
                        font: crate::ui::core::theme::font::MEDIUM,
                        align_y: Vertical::Top,
                        ..canvas::Text::default()
                    });
                }
            }
        })]
    }
}

/// The dots of one track of the overlay: their radius and colour.
#[derive(Debug, Clone, PartialEq)]
pub struct DotTrack {
    pub radius: f32,
    pub color: Color,
    pub dots: Vec<Dot>,
}

/// The overlay's tracks, in the order they are drawn: F1, F2, F3 (1.1 px,
/// [`FORMANT_COLORS`] at 90 %), then F0 on top (1.4 px, [`F0_COLOR`]).
fn dot_tracks<T, C: Iterator<Item = Point>>(
    [f0, f1, f2, f3]: [T; 4],
    height: f32,
    centers: impl Fn(T) -> C,
) -> Vec<DotTrack> {
    let [c1, c2, c3] = FORMANT_COLORS;
    [
        (f1, 1.1, c1),
        (f2, 1.1, c2),
        (f3, 1.1, c3),
        (f0, 1.4, F0_COLOR),
    ]
    .map(|(track, radius, color)| DotTrack {
        radius,
        color: alpha(color, 0.9),
        dots: merged_dots(centers(track), radius, height),
    })
    .into()
}

/// The dots [`FormantTrackPainter`] draws in a `size` box ([`dot_tracks`]):
/// one per frame with a frequency in (0, `max_hz`], at the frame's window
/// centre on the time axis — the middle of the image column
/// [`SpectrogramImage`] draws for the same frame, so dots sit on the ridges
/// AND under the playhead at the moment they mark (not `(fr + 0.5) / frames`:
/// the frame count is not the box length).
pub fn formant_dots(
    metrics: &dyn FormantTracks,
    max_hz: f64,
    timeline_duration_ms: i64,
    size: Size,
) -> Vec<DotTrack> {
    let frames = metrics.frames();
    let dur = timeline_duration_ms;
    if frames == 0 || dur <= 0 {
        return Vec::new();
    }
    let (w, h) = (f64::from(size.width), f64::from(size.height));
    let tracks = [metrics.f0(), metrics.f1(), metrics.f2(), metrics.f3()];
    dot_tracks(tracks, size.height, |f| {
        f.iter()
            .enumerate()
            .take(frames)
            .filter_map(move |(fr, &hz)| {
                let hz = f64::from(hz);
                if hz.is_nan() || hz <= 0.0 || hz > max_hz {
                    return None;
                }
                let x = metrics.time_of_frame(fr as i64) * 1000.0 / dur as f64 * w;
                let y = (1.0 - hz / max_hz) * h;
                Some(Point::new(x as f32, y as f32))
            })
    })
}

/// Draws `overlay`, a track at a time.
fn draw_overlay_dots(frame: &mut Frame, overlay: Vec<DotTrack>) {
    for track in overlay {
        draw_dots(frame, track.dots, track.radius, track.color);
    }
}

/// `FormantTrackPainter`: the F0 pitch track and the F1/F2/F3 formant tracks
/// over the spectrogram (see [`formant_dots`]). The box spans
/// `timeline_duration_ms` of the metrics' own time, exactly like the
/// [`SpectrogramImage`] under it.
pub struct FormantTrackPainter {
    pub metrics: Arc<dyn FormantTracks>,
    pub max_hz: f64,
    pub timeline_duration_ms: i64,
}

impl<M> canvas::Program<M> for FormantTrackPainter {
    type State = KeyedCache<(Same<dyn FormantTracks>, u64, i64)>;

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
            self.max_hz.to_bits(),
            self.timeline_duration_ms,
        );
        vec![state.draw(renderer, bounds.size(), key, |frame| {
            let dots = formant_dots(
                self.metrics.as_ref(),
                self.max_hz,
                self.timeline_duration_ms,
                bounds.size(),
            );
            draw_overlay_dots(frame, dots);
        })]
    }
}

/// The dots [`LiveFormantPainter`] draws: each rolling history (one value
/// per spectrogram column) spread across the width, column c at
/// `(c + 0.5) / n`.
pub fn live_formant_dots(
    f0: &[f64],
    f1: &[f64],
    f2: &[f64],
    f3: &[f64],
    max_hz: f64,
    size: Size,
) -> Vec<DotTrack> {
    let (w, h) = (f64::from(size.width), f64::from(size.height));
    dot_tracks([f0, f1, f2, f3], size.height, |f| {
        let n = f.len();
        f.iter().enumerate().filter_map(move |(c, &hz)| {
            if hz.is_nan() || hz <= 0.0 || hz > max_hz {
                return None;
            }
            let x = (c as f64 + 0.5) / n as f64 * w;
            let y = (1.0 - hz / max_hz) * h;
            Some(Point::new(x as f32, y as f32))
        })
    })
}

/// `LiveFormantPainter`: the live equivalent of [`FormantTrackPainter`],
/// rolling F0/F1/F2/F3 histories over the scrolling live spectrogram. Its
/// histories change every tick, so it always redraws.
#[derive(Debug, Clone)]
pub struct LiveFormantPainter {
    pub f0: Vec<f64>,
    pub f1: Vec<f64>,
    pub f2: Vec<f64>,
    pub f3: Vec<f64>,
    pub max_hz: f64,
}

impl<M> canvas::Program<M> for LiveFormantPainter {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let dots = live_formant_dots(
            &self.f0,
            &self.f1,
            &self.f2,
            &self.f3,
            self.max_hz,
            bounds.size(),
        );
        draw_overlay_dots(&mut frame, dots);
        vec![frame.into_geometry()]
    }
}

/// `VowelSpacePainter`: an F1×F2 vowel chart — reference vowels as faint
/// labels plus a coral dot at the current frame's formants. High F2 sits
/// left and high F1 sits low, the usual IPA-style layout.
#[derive(Debug, Clone, Copy)]
pub struct VowelSpacePainter {
    pub f1: f64,
    pub f2: f64,
}

const F1_LO: f64 = 200.0;
const F1_HI: f64 = 1000.0;
const F2_LO: f64 = 600.0;
const F2_HI: f64 = 2700.0;

/// Reference vowels (label, F1, F2) — neutral adult values — the seven the
/// Vowel tab's readout beside the chart and the Vocal tract tab's map name
/// a voice by, where they place them
/// (`vocal_tract_view::readouts::VOWELS`), so a voice on a dot reads its
/// name. As "i", "e", "a", "o" and "u", the dot "a" read “ah” in the
/// readout, whose “a” is the vowel of "cat"; as five of the seven, at
/// places of their own, the readout named a voice “a” or “aw” where the
/// chart had no such dot.
pub const VOWEL_REFS: [(&str, f64, f64); 7] = [
    ("ee", 280.0, 2250.0),
    ("eh", 530.0, 1840.0),
    ("a", 690.0, 1660.0),
    ("ah", 720.0, 1090.0),
    ("aw", 570.0, 840.0),
    ("oh", 450.0, 880.0),
    ("oo", 310.0, 870.0),
];

/// Where a vowel with formants (`f1`, `f2`) sits on a `size` chart.
pub fn vowel_position(f1: f64, f2: f64, size: Size) -> Point {
    let x = (1.0 - (f2 - F2_LO) / (F2_HI - F2_LO)).clamp(0.0, 1.0) * f64::from(size.width);
    let y = ((f1 - F1_LO) / (F1_HI - F1_LO)).clamp(0.0, 1.0) * f64::from(size.height);
    Point::new(x as f32, y as f32)
}

impl<M> canvas::Program<M> for VowelSpacePainter {
    type State = KeyedCache<[u64; 2]>;

    fn draw(
        &self,
        cache: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        // By their bits: one that was not found is no number, and unlike
        // itself.
        let key = [self.f1.to_bits(), self.f2.to_bits()];
        vec![cache.draw(renderer, size, key, |frame| {
            // A faint quarter grid (`GRID`) to read positions by.
            let grid = Stroke::default().with_color(Studio::GRID).with_width(1.0);
            for k in 1..4 {
                let x = (size.width * k as f32 / 4.0).round() + 0.5;
                let y = (size.height * k as f32 / 4.0).round() + 0.5;
                frame.stroke(
                    &Path::line(Point::new(x, 0.0), Point::new(x, size.height)),
                    grid,
                );
                frame.stroke(
                    &Path::line(Point::new(0.0, y), Point::new(size.width, y)),
                    grid,
                );
            }
            for (label, rf1, rf2) in VOWEL_REFS {
                let p = vowel_position(rf1, rf2, size);
                frame.fill(&Path::circle(p, 2.5), Studio::TEXT_DISABLED);
                // The reference vowel: 11 px Inter, `TEXT_FAINT`.
                frame.fill_text(canvas::Text {
                    content: label.to_string(),
                    position: p + Vector::new(5.0, -7.0),
                    color: Studio::TEXT_FAINT,
                    size: Pixels(11.0),
                    line_height: crate::ui::core::text::NATURAL,
                    font: crate::ui::core::theme::font::REGULAR,
                    align_y: Vertical::Top,
                    ..canvas::Text::default()
                });
            }
            if !self.f1.is_nan() && !self.f2.is_nan() && self.f1 > 0.0 && self.f2 > 0.0 {
                let at = vowel_position(self.f1, self.f2, size);
                // A soft halo, then the dot ringed in the well's colour.
                frame.fill(&Path::circle(at, 9.0), alpha(Studio::TEXT_PRIMARY, 0.10));
                let dot = Path::circle(at, 4.5);
                frame.fill(&dot, Studio::TEXT_PRIMARY);
                frame.stroke(
                    &dot,
                    Stroke::default().with_color(Studio::WELL).with_width(1.5),
                );
            }
        })]
    }
}

#[cfg(test)]
mod tests;
