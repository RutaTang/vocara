//! A take of several clips exported as one file ([`AudioExporter::export_lane`]):
//! what the lane plays, each sample as its clip has it.
#![cfg(unix)]

use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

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
        LaneClip { path, start_ms }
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
        let first = noise((48_000 + 5) * frame, 1);
        let last = noise(20_001 * frame, 2);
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

// A clip that runs on a few frames past the millisecond the next one starts
// at gives way there, as any clip under another.
#[test]
fn halves_that_touch_come_out_as_the_one_file_they_were() {
    let f = Fixture::new();
    let whole = noise(44_100 * 2, 3);
    // Cut at 333 ms: 14,685 frames at 44.1 kHz.
    let cut = 14_685 * 2;
    let out = f.export(&[
        f.clip("a.wav", 1_000, &wav(PCM16, 1, 44_100, &whole[..cut])),
        f.clip("b.wav", 1_333, &wav(PCM16, 1, 44_100, &whole[cut..])),
    ]);
    assert!(out == wav(PCM16, 1, 44_100, &whole));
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
    };
    assert_eq!(export(&gone), "The audio file for this take is missing.");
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
    // The kernel's always-full disk.
    #[cfg(target_os = "linux")]
    {
        let said = f
            .exporter("/dev/full")
            .export_lane(&[clip.clone(), clip], "Take.wav", "take");
        assert_eq!(said, Err(full.to_string()));
    }
}
