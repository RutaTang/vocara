//! A take of several clips exported as one file ([`AudioExporter::export_lane`]):
//! what the lane plays, each sample as its clip has it.
#![cfg(unix)]

use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use vocara_engine::node::{Node, ProcessIo};
use vocara_engine::source::{BufferSource, Cut};
use vocara_model::models::audio_track::lane_pieces;
use vocara_model::util::id::new_id;
use vocara_services::audio_edit_service::AudioEditService;
use vocara_services::audio_exporter::AudioExporter;
use vocara_services::audio_file_service::AudioFileService;
use vocara_services::lane_export::LaneClip;
use vocara_services::local_storage_service::LocalStorageService;
use vocara_services::recording_finalizer::RecordingFinalizer;

/// How a test's WAV stores its samples: the format tag and the bits.
type Format = (u16, u16);
const PCM16: Format = (1, 16);
const PCM24: Format = (1, 24);
const PCM32: Format = (1, 32);
const FLOAT32: Format = (3, 32);
const FLOAT64: Format = (3, 64);

/// A WAV of `data`, the bytes of its samples.
fn wav(format: Format, channels: u16, rate: u32, data: &[u8]) -> Vec<u8> {
    let frame = channels * format.1 / 8;
    let mut out = Vec::new();
    out.extend(b"RIFF");
    out.extend((36 + data.len() as u32 + data.len() as u32 % 2).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(format.0.to_le_bytes());
    out.extend(channels.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * u32::from(frame)).to_le_bytes());
    out.extend(frame.to_le_bytes());
    out.extend(format.1.to_le_bytes());
    out.extend(b"data");
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out.resize(out.len() + data.len() % 2, 0);
    out
}

/// Bytes no two frames of which are alike, `len` of them.
fn noise(len: usize, seed: u32) -> Vec<u8> {
    let mut state = seed;
    let mut next = || {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (state >> 16) as u8
    };
    (0..len).map(|_| next()).collect()
}

/// `len` float samples between -0.9 and 0.9, as bytes.
fn floats(len: usize, seed: u32) -> Vec<u8> {
    let bytes = noise(len * 2, seed);
    let ints = bytes.as_chunks::<2>().0.iter().copied();
    ints.map(i16::from_le_bytes)
        .flat_map(|v| (f32::from(v) / 32_768.0 * 0.9).to_le_bytes())
        .collect()
}

/// `len` samples of `format`, as bytes: any there are, that are numbers.
fn samples(format: Format, len: usize, seed: u32) -> Vec<u8> {
    match format {
        FLOAT32 => floats(len, seed),
        FLOAT64 => as_floats(&floats(len, seed))
            .into_iter()
            .flat_map(|v| f64::from(v).to_le_bytes())
            .collect(),
        (_, bits) => noise(len * usize::from(bits / 8), seed),
    }
}

/// How long the song stores a clip of the file `bytes`: to the millisecond,
/// as an import measures it. 10 ms for a file that is no WAV.
fn stored_ms(bytes: &[u8]) -> i64 {
    if !bytes.starts_with(b"RIFF") {
        return 10;
    }
    let at = |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    let frame = u32::from(u16::from_le_bytes([bytes[32], bytes[33]]));
    (f64::from(at(40) / frame) * 1_000.0 / f64::from(at(24))).round() as i64
}

/// Numbers below a bound, the same every run.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

fn as_floats(data: &[u8]) -> Vec<f32> {
    let samples = data.as_chunks::<4>().0.iter().copied();
    samples.map(f32::from_le_bytes).collect()
}

struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Fixture {
        Fixture {
            dir: tempfile::tempdir().expect("a temp dir"),
        }
    }

    fn path(&self, name: &str) -> String {
        self.dir.path().join(name).to_string_lossy().into_owned()
    }

    /// A clip at `start_ms` whose file holds `bytes`.
    fn clip(&self, name: &str, start_ms: i64, bytes: &[u8]) -> LaneClip {
        let path = self.path(name);
        fs::write(&path, bytes).expect("a clip");
        LaneClip {
            path,
            start_ms,
            duration_ms: stored_ms(bytes),
        }
    }

    /// An exporter whose save panel answers `dest`.
    fn exporter(&self, dest: &str) -> AudioExporter {
        let root = self.dir.path().join("app");
        let files = AudioFileService::new(Arc::new(LocalStorageService::with_root(&root)));
        let dest = dest.to_string();
        AudioExporter::new(Arc::new(files), move |_| Ok(Some(dest.clone())))
            .with_finalizer(Arc::new(RecordingFinalizer::for_testing()))
    }

    /// The file the lane of `clips` is exported as.
    fn export(&self, clips: &[LaneClip]) -> Vec<u8> {
        let dest = self.path("out.wav");
        let said = self.exporter(&dest).export_lane(clips, "Take.wav", "take");
        assert_eq!(said, Ok(Some(format!("Exported to {dest}"))));
        fs::read(&dest).expect("the export")
    }
}

// Each format an uncompressed clip has, copied byte for byte, with silence
// between, from the first clip's start; no length is rounded to a
// millisecond (the first clip ends 5 frames past one), and a data chunk of
// an odd length is padded.
#[test]
fn clips_of_one_format_come_out_byte_for_byte_with_silence_between() {
    for (format, channels) in [
        ((1, 8), 1),
        (PCM16, 1),
        (PCM16, 2),
        (PCM24, 1),
        (PCM24, 2),
        (PCM32, 1),
        (FLOAT32, 1),
        (FLOAT32, 2),
        (FLOAT64, 1),
    ] {
        let f = Fixture::new();
        let frame = usize::from(format.1 / 8 * channels);
        // Longer than one block of the copy.
        let first = samples(format, (48_000 + 5) * usize::from(channels), 1);
        let last = samples(format, 20_001 * usize::from(channels), 2);
        // Out of order on the lane, and not from the song's start.
        let out = f.export(&[
            f.clip("b.wav", 3_500, &wav(format, channels, 48_000, &last)),
            f.clip("a.wav", 2_000, &wav(format, channels, 48_000, &first)),
        ]);
        let zero = if format.1 == 8 { 128 } else { 0 };
        let mut data = first.clone();
        data.resize(1_500 * 48 * frame, zero);
        data.extend(&last);
        let expected = wav(format, channels, 48_000, &data);
        assert!(out == expected, "{format:?}, {channels} channels");
    }
}

// Where clips overlap the one on top is heard, whole and as it is; the one
// below stops there and goes on after it, faded over 3 ms as in playback
// (cut off at once it clicks).
#[test]
fn the_clip_on_top_is_heard_and_the_one_below_fades_at_the_cuts() {
    let f = Fixture::new();
    let below = floats(48_000, 1);
    let above = floats(4_800, 2);
    let out = f.export(&[
        f.clip("below.wav", 0, &wav(FLOAT32, 1, 48_000, &below)),
        f.clip("above.wav", 500, &wav(FLOAT32, 1, 48_000, &above)),
    ]);
    let (out, below, above) = (as_floats(&out[44..]), as_floats(&below), as_floats(&above));
    assert_eq!(out.len(), 48_000);
    let (cut, on, fade) = (24_000, 28_800, 144);
    assert!(out[..cut - fade] == below[..cut - fade]);
    assert!(out[cut..on] == above[..]);
    assert!(out[on + fade..] == below[on + fade..]);
    let gains = |at: std::ops::Range<usize>| -> Vec<f32> {
        at.filter(|i| below[*i].abs() > 0.1)
            .map(|i| out[i] / below[i])
            .collect()
    };
    let (going, coming) = (gains(cut - fade..cut), gains(on..on + fade));
    assert!(going.windows(2).all(|g| g[1] <= g[0] + 1e-6), "{going:?}");
    assert!(coming.windows(2).all(|g| g[1] + 1e-6 >= g[0]), "{coming:?}");
    assert!(going[0] > 0.99 && going.last().is_some_and(|g| *g < 0.01));
    assert!(coming[0] < 0.01 && coming.last().is_some_and(|g| *g > 0.99));
}

// At 44.1 kHz a millisecond is no whole number of frames: the start of the
// second half and the end of the first, rounded apart, left a frame of
// silence between them, or had the first fade out for one frame too many.
// Another clip first, so that the halves are not where nothing is rounded.
#[test]
fn halves_that_touch_come_out_as_the_one_file_they_were() {
    let f = Fixture::new();
    let storage = LocalStorageService::with_root(f.dir.path().join("app"));
    let edits = AudioEditService::new(Arc::new(AudioFileService::new(Arc::new(storage))));
    let whole = noise(44_100 * 2, 3);
    let source = f.clip("whole.wav", 0, &wav(PCM16, 1, 44_100, &whole));
    let head = f.clip("head.wav", 0, &wav(PCM16, 1, 44_100, &[1, 0]));
    for start_ms in 1..=10 {
        for cut_ms in 330..340 {
            let halves = edits.split_wav(&new_id(), &source.path, cut_ms);
            let halves = halves.expect("the halves");
            let half = |path: &str, start_ms| LaneClip {
                path: path.to_string(),
                start_ms,
                duration_ms: stored_ms(&fs::read(path).expect("a half")),
            };
            let out = f.export(&[
                head.clone(),
                half(&halves.first_path, start_ms),
                half(&halves.second_path, start_ms + cut_ms),
            ]);
            let from = 44 + (start_ms as f64 * 44.1).round() as usize * 2;
            assert!(out[from..] == whole[..], "{start_ms} ms, cut at {cut_ms}");
        }
    }
}

/// The lane of `clips` as playback has it at 48 kHz, on one channel: each
/// piece in the engine's own source, staged as `ve_track_span` stages it.
fn played(clips: &[LaneClip]) -> Vec<f32> {
    let lengths: Vec<(i64, i64)> = clips.iter().map(|c| (c.start_ms, c.duration_ms)).collect();
    let mut mix: Vec<f32> = Vec::new();
    for p in lane_pieces(&lengths) {
        let file = fs::read(&clips[p.clip].path).expect("a clip");
        let mono = as_floats(&file[44..]);
        let cut = Cut {
            fade_in: p.fade_in,
            fade_out: p.fade_out,
        };
        let start = p.start_ms * 48;
        let len = p.fade_out.then_some(p.duration_ms * 48);
        let mut source =
            BufferSource::from_mono(&mono, start).with_span(p.src_offset_ms * 48, len, cut);
        let frames = usize::try_from(source.len_frames()).expect("a length");
        if frames == 0 {
            continue; // Past the end of a file shorter than it is stored.
        }
        let mut out = vec![0.0f32; frames * 2];
        source.process(&mut ProcessIo {
            inputs: &[],
            outputs: &mut [&mut out[..]],
            frames,
            tl: start,
            sr: 48_000.0,
        });
        let at = usize::try_from(start).expect("a start");
        mix.resize(mix.len().max(at + frames), 0.0);
        for (i, frame) in out.as_chunks::<2>().0.iter().enumerate() {
            mix[at + i] += frame[0];
        }
    }
    mix
}

// Clips of any length, as recordings are, laid anywhere, some stored longer
// than their file or without a length. The export cut each at its file's
// last frame where playback cuts at the millisecond stored, so it was a few
// milliseconds off at most cuts.
#[test]
fn any_lane_comes_out_frame_for_frame_as_it_plays() {
    let mut rng = Rng(0x1234_5678_9abc);
    for lane in 0..150 {
        let f = Fixture::new();
        let mut clips = Vec::new();
        for i in 0..2 + rng.below(5) {
            let frames = 48 + rng.below(20_000) as usize;
            let data = floats(frames, rng.below(1 << 30) as u32);
            let start_ms = rng.below(800) as i64;
            let file = wav(FLOAT32, 1, 48_000, &data);
            let mut clip = f.clip(&format!("{i}.wav"), start_ms, &file);
            match rng.below(12) {
                0 => clip.duration_ms = 0,
                1 => clip.duration_ms += 200,
                _ => {}
            }
            clips.push(clip);
        }
        let out = as_floats(&f.export(&clips)[44..]);
        let origin = clips.iter().map(|c| c.start_ms).min().expect("a clip") * 48;
        let played = &played(&clips)[origin as usize..];
        assert_eq!(out.len(), played.len(), "lane {lane}: {clips:?}");
        let off = out
            .iter()
            .zip(played)
            .position(|(a, b)| (a - b).abs() > 1e-6);
        assert_eq!(off, None, "lane {lane}: {clips:?}");
    }
}

// Covered whole by the clip above, it stopped the export when its file was
// gone or damaged, and set the rate and the channels.
#[test]
fn a_clip_nobody_hears_is_no_part_of_the_export() {
    let f = Fixture::new();
    let sung = noise(4_800 * 2, 1);
    let hidden = f.clip("hidden.wav", 10, &wav(PCM16, 2, 96_000, &noise(960 * 4, 2)));
    let clips = [
        hidden.clone(),
        f.clip("sung.wav", 0, &wav(PCM16, 1, 48_000, &sung)),
    ];
    let expected = wav(PCM16, 1, 48_000, &sung);
    assert!(f.export(&clips) == expected, "at its rate and channels");
    fs::write(&hidden.path, b"damaged").expect("a clip");
    assert!(f.export(&clips) == expected, "damaged");
    fs::remove_file(&hidden.path).expect("a clip");
    assert!(f.export(&clips) == expected, "gone");
}

// The engine plays such a sample as silence; copied, it can be anything in
// another app.
#[test]
fn a_sample_that_is_no_number_is_silent() {
    let f = Fixture::new();
    let mut sung = as_floats(&floats(4_800, 1));
    let clean = sung.clone();
    sung[100] = f32::NAN;
    sung[200] = f32::INFINITY;
    let bytes: Vec<u8> = sung.iter().flat_map(|v| v.to_le_bytes()).collect();
    let out = f.export(&[
        f.clip("a.wav", 0, &wav(FLOAT32, 1, 48_000, &bytes)),
        f.clip("b.wav", 100, &wav(FLOAT32, 1, 48_000, &floats(48, 2))),
    ]);
    let out = as_floats(&out[44..]);
    assert_eq!((out[100], out[200]), (0.0, 0.0));
    let kept = |i: &usize| *i != 100 && *i != 200;
    assert!((0..4_800).filter(kept).all(|i| out[i] == clean[i]));
}

// A mono 16-bit take, a stereo 24-bit one and a float one: a float file
// holds every sample of each, a mono one on both channels.
#[test]
fn clips_of_several_formats_lose_nothing() {
    let f = Fixture::new();
    let (narrow, wide, float) = (noise(100 * 2, 1), noise(100 * 6, 2), floats(96, 3));
    let out = f.export(&[
        f.clip("a.wav", 0, &wav(PCM16, 1, 48_000, &narrow)),
        f.clip("b.wav", 10, &wav(PCM24, 2, 48_000, &wide)),
        f.clip("c.wav", 20, &wav(FLOAT32, 1, 48_000, &float)),
    ]);
    let mut samples: Vec<f32> = Vec::new();
    for b in narrow.as_chunks::<2>().0 {
        let v = f32::from(i16::from_le_bytes(*b)) / 32_768.0;
        samples.extend([v, v]);
    }
    samples.resize(480 * 2, 0.0);
    for b in wide.as_chunks::<3>().0 {
        samples.push((i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0);
    }
    samples.resize(960 * 2, 0.0);
    samples.extend(as_floats(&float).into_iter().flat_map(|v| [v, v]));
    let data: Vec<u8> = samples.iter().flat_map(|v| v.to_le_bytes()).collect();
    assert!(out == wav(FLOAT32, 2, 48_000, &data));
}

// A 32-bit float rounds a 32-bit integer.
#[test]
fn a_32_bit_integer_clip_beside_a_float_one_goes_out_as_doubles() {
    let f = Fixture::new();
    let (ints, float) = (noise(48 * 4, 1), floats(48, 2));
    let out = f.export(&[
        f.clip("a.wav", 0, &wav(PCM32, 1, 48_000, &ints)),
        f.clip("b.wav", 1, &wav(FLOAT32, 1, 48_000, &float)),
    ]);
    let ints = ints.as_chunks::<4>().0.iter().copied();
    let ints = ints.map(|b| f64::from(i32::from_le_bytes(b)) / 2_147_483_648.0);
    let floats = as_floats(&float).into_iter().map(f64::from);
    let data: Vec<u8> = ints.chain(floats).flat_map(f64::to_le_bytes).collect();
    assert!(out == wav(FLOAT64, 1, 48_000, &data));
}

/// `seconds` of a tone at `rate`, as 16-bit samples.
fn tone(rate: u32, frames: usize) -> Vec<u8> {
    (0..frames)
        .flat_map(|i| {
            let phase = std::f64::consts::TAU * 1_000.0 * i as f64 / f64::from(rate);
            ((phase.sin() * 16_384.0) as i16).to_le_bytes()
        })
        .collect()
}

// The clips below the highest rate are converted to it, as long as they
// were to the sample; the others stay as they are.
#[test]
fn clips_of_two_rates_go_out_at_the_higher_one() {
    let f = Fixture::new();
    let (slow, fast) = (tone(44_100, 44_100), floats(4_800, 1));
    let out = f.export(&[
        f.clip("slow.wav", 0, &wav(PCM16, 1, 44_100, &slow)),
        f.clip("fast.wav", 1_500, &wav(FLOAT32, 1, 48_000, &fast)),
    ]);
    assert_eq!(out[24..28], 48_000u32.to_le_bytes());
    let samples = as_floats(&out[44..]);
    assert_eq!(samples.len(), 72_000 + 4_800);
    assert!(samples[72_000..] == as_floats(&fast));
    assert!(samples[48_000..72_000].iter().all(|v| *v == 0.0));
    // Within half a frame of where it was (the kernel's delay is no whole
    // number of them).
    for (i, v) in samples.iter().enumerate().take(47_000).skip(1_000) {
        let ideal = (std::f64::consts::TAU * 1_000.0 * i as f64 / 48_000.0).sin() * 0.5;
        assert!(
            (f64::from(*v) - ideal).abs() < 0.033,
            "frame {i}: {v} for {ideal}"
        );
    }
}

// An mp3 imported by an earlier build plays, so it is exported too.
#[test]
fn a_compressed_clip_is_decoded_with_the_quit_held() {
    let f = Fixture::new();
    let decoded = wav(FLOAT32, 2, 48_000, &floats(960, 1));
    let clips = [
        f.clip("a.mp3", 0, b"ID3 not a wav"),
        f.clip("b.wav", 10, &wav(FLOAT32, 2, 48_000, &floats(960, 2))),
    ];
    let dest = f.path("out.wav");
    let finalizer = Arc::new(RecordingFinalizer::for_testing());
    let held = Arc::new(AtomicBool::new(false));
    let exporter = {
        let (decoded, finalizer, held) = (decoded.clone(), finalizer.clone(), held.clone());
        f.exporter(&dest)
            .with_finalizer(finalizer.clone())
            .with_decode(move |path, out| {
                assert!(path.ends_with("a.mp3"));
                held.store(finalizer.has_active(), Ordering::SeqCst);
                fs::write(out, &decoded)
            })
    };
    let said = exporter.export_lane(&clips, "Take.wav", "take");
    assert_eq!(said, Ok(Some(format!("Exported to {dest}"))));
    assert!(held.load(Ordering::SeqCst));
    assert!(!finalizer.has_active());
    let mut data = floats(960, 1);
    data.extend(floats(960, 2));
    assert!(fs::read(&dest).expect("the export") == wav(FLOAT32, 2, 48_000, &data));
}

#[test]
fn what_cannot_be_exported_says_why_and_leaves_no_file() {
    let f = Fixture::new();
    let good = f.clip("a.wav", 0, &wav(PCM16, 1, 48_000, &noise(96, 1)));
    let dest = f.path("out.wav");
    let export = |other: &LaneClip| {
        let clips = [good.clone(), other.clone()];
        let said = f.exporter(&dest).export_lane(&clips, "Take.wav", "take");
        assert!(!Path::new(&dest).exists());
        said.expect_err("a refusal")
    };
    assert_eq!(
        export(&f.clip("b.mp3", 10, b"not audio")),
        "Some of this take\u{2019}s audio can\u{2019}t be read, so it can\u{2019}t be exported."
    );
    let gone = LaneClip {
        path: f.path("gone.wav"),
        start_ms: 10,
        duration_ms: 10,
    };
    assert_eq!(
        export(&gone),
        "Some of this take\u{2019}s audio is missing, so it can\u{2019}t be exported."
    );
    // Ten hours on: past what a WAV's 32-bit sizes hold.
    let far = f.clip(
        "c.wav",
        36_000_000,
        &wav(FLOAT32, 2, 48_000, &floats(96, 1)),
    );
    assert_eq!(
        export(&far),
        "This take is too long for one WAV file. Export its clips one at a time."
    );
    // Onto one of its own clips.
    let clips = [
        good.clone(),
        f.clip("d.wav", 10, &wav(PCM16, 1, 48_000, &[1, 2])),
    ];
    let said = f
        .exporter(&clips[1].path)
        .export_lane(&clips, "Take.wav", "take");
    assert!(said.is_err_and(|s| s.contains("own audio file")));
}

// "Couldn't export the audio to that location" named the location, not what
// was wrong with it.
#[test]
fn a_full_disk_is_said_so() {
    let f = Fixture::new();
    let clip = f.clip("a.wav", 0, &wav(PCM16, 1, 48_000, &noise(96, 1)));
    let full = "There isn\u{2019}t enough free space to export the audio. Free up some space, or \
                export it to another disk.";
    let single = f
        .exporter(&f.path("out.wav"))
        .with_copy(|_, _| Err(io::Error::from_raw_os_error(28)));
    let said = single.export(&clip.path, "Take.wav", "take", "audio");
    assert_eq!(said, Err(full.to_string()));
    // The disk the clips are converted on, which is not the one picked.
    let old = f.clip("b.mp3", 10, b"not a wav");
    let said = f
        .exporter(&f.path("out.wav"))
        .with_decode(|_, _| Err(io::Error::from_raw_os_error(28)))
        .export_lane(&[clip.clone(), old], "Take.wav", "take");
    assert_eq!(
        said,
        Err(
            "There isn\u{2019}t enough free space on your startup disk to convert the audio for \
             the export. Free up some space, then try again."
                .to_string()
        )
    );
    // The kernel's always-full disk.
    #[cfg(target_os = "linux")]
    {
        let said = f
            .exporter("/dev/full")
            .export_lane(&[clip.clone(), clip], "Take.wav", "take");
        assert_eq!(said, Err(full.to_string()));
    }
}
