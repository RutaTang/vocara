//! One WAV of what a lane of several clips plays: from the first clip's start
//! to the last one's end, the clip on top where clips overlap
//! ([`lane_visible_spans`]), silence where there is none. Of the lane's mixer
//! settings and effects it has nothing, as a single clip's file has none.
//!
//! A clip's samples are copied as they are. What changes them:
//! - a cut, where a clip stacked above takes over or lets go, fades over the
//!   3 ms playback fades it, for it would click;
//! - clips of several sample formats are written as float samples, wide
//!   enough to hold each of them exactly;
//! - where the clips' sample rates differ, those below the highest are
//!   converted to it, and mono plays on both of a stereo file's channels.
//!
//! The clips are read, converted and written in blocks, so a lane of any
//! length takes little memory. Compressed audio alone is decoded whole, as
//! its import does.

use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use vocara_engine::declick::fade_shape;
use vocara_engine::resample::{frames_after, BlockResampler};
use vocara_engine::source::CUT_FADE_FRAMES;
use vocara_model::models::audio_track::lane_visible_spans;
use vocara_model::util::export_copy::exports;
use vocara_model::util::id::new_id;

use crate::audio_edit_service::{
    compatible_for_merge, eff_fmt, fmt_u16, frames_at, open_for_read, parse_wav_at_path,
    wav_header, WavLayout,
};
use crate::engine::ENGINE_RATE;

/// One of a lane's clips: its audio file, and where it starts on the
/// timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneClip {
    pub path: String,
    pub start_ms: i64,
}

/// Decodes the audio file of its first path into a WAV at its second (what
/// the engine does; a test seam).
pub(crate) type Transcode = dyn Fn(&str, &str) -> io::Result<()> + Send + Sync;

/// The frames read and written at a time.
const BLOCK: i64 = 1 << 14;

/// How one sample is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Coding {
    U8,
    I16,
    I24,
    I32,
    F32,
    F64,
}

impl Coding {
    fn of(fmt: &[u8]) -> Option<Coding> {
        match (eff_fmt(fmt), fmt_u16(fmt, 14)) {
            (1, 1..=8) => Some(Coding::U8),
            (1, 9..=16) => Some(Coding::I16),
            (1, 17..=24) => Some(Coding::I24),
            (1, 25..=32) => Some(Coding::I32),
            (3, 32) => Some(Coding::F32),
            (3, 64) => Some(Coding::F64),
            _ => None,
        }
    }

    fn bytes(self) -> usize {
        match self {
            Coding::U8 => 1,
            Coding::I16 => 2,
            Coding::I24 => 3,
            Coding::I32 | Coding::F32 => 4,
            Coding::F64 => 8,
        }
    }

    /// The sample in `b`, full scale at 1.
    fn read(self, b: &[u8]) -> f64 {
        match self {
            Coding::U8 => (f64::from(b[0]) - 128.0) / 128.0,
            Coding::I16 => f64::from(i16::from_le_bytes([b[0], b[1]])) / 32_768.0,
            Coding::I24 => f64::from(i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) / 8_388_608.0,
            Coding::I32 => {
                f64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]])) / 2_147_483_648.0
            }
            Coding::F32 => f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
            Coding::F64 => f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
        }
    }

    /// Appends the sample `v` to `out`: what [`Coding::read`] read comes back
    /// byte for byte.
    fn write(self, v: f64, out: &mut Vec<u8>) {
        // A cast saturates at both ends of the integer.
        match self {
            Coding::U8 => out.push((v * 128.0 + 128.0).round() as u8),
            Coding::I16 => out.extend(((v * 32_768.0).round() as i16).to_le_bytes()),
            Coding::I24 => {
                let whole = (v * 8_388_608.0).round().clamp(-8_388_608.0, 8_388_607.0) as i32;
                out.extend(&whole.to_le_bytes()[..3]);
            }
            Coding::I32 => out.extend(((v * 2_147_483_648.0).round() as i32).to_le_bytes()),
            Coding::F32 => out.extend((v as f32).to_le_bytes()),
            Coding::F64 => out.extend(v.to_le_bytes()),
        }
    }
}

/// A clip's audio, in a WAV.
struct Source {
    path: String,
    wav: WavLayout,
    coding: Coding,
    channels: usize,
    rate: u32,
    frames: i64,
}

impl Source {
    fn open(path: &str) -> io::Result<Source> {
        let source = parse_wav_at_path(path)?.and_then(|wav| {
            Some(Source {
                path: path.to_string(),
                coding: Coding::of(&wav.fmt)?,
                channels: usize::try_from(fmt_u16(&wav.fmt, 2)).ok()?,
                rate: u32::try_from(wav.sample_rate).ok()?,
                frames: wav.data_len / wav.block_align,
                wav,
            })
        });
        source.ok_or_else(unreadable)
    }

    /// Its file, at frame `at`.
    fn at(&self, at: i64) -> io::Result<File> {
        let mut file = open_for_read(&self.path)?;
        file.seek(SeekFrom::Start(
            (self.wav.data_start + at * self.wav.block_align) as u64,
        ))?;
        Ok(file)
    }

    /// Reads the next `frames` frames of `file` into `block`.
    fn read(&self, file: &mut File, frames: i64, block: &mut Vec<u8>) -> io::Result<()> {
        block.resize((frames * self.wav.block_align) as usize, 0);
        file.read_exact(block)
    }

    /// Itself at `rate`, in a file of `folder`.
    fn at_rate(self, rate: u32, folder: &Folder) -> io::Result<Source> {
        let fail = |e: String| io::Error::other(e);
        let path = folder.file();
        // Counted as the export's progress, which a quit waits on.
        exports().copy_with(&path, |path| {
            let frames = self.frames as u64;
            let mut resampler =
                BlockResampler::new(self.rate, rate, self.channels, frames).map_err(fail)?;
            let len = frames_after(frames, self.rate, rate) as i64;
            let fmt = float_fmt(self.channels, rate, Coding::F32);
            let mut out = BufWriter::new(File::create(path)?);
            out.write_all(&header(&fmt, len)?)?;
            let mut file = self.at(0)?;
            let (mut block, mut samples, mut made) = (Vec::new(), Vec::new(), Vec::new());
            let mut write = |made: &mut Vec<f64>, bytes: &mut Vec<u8>| {
                bytes.clear();
                for v in made.drain(..) {
                    Coding::F32.write(v, bytes);
                }
                out.write_all(bytes)
            };
            let mut at = 0;
            while at < self.frames {
                let n = BLOCK.min(self.frames - at);
                self.read(&mut file, n, &mut block)?;
                samples.clear();
                samples.extend(
                    block
                        .chunks_exact(self.coding.bytes())
                        .map(|b| self.coding.read(b)),
                );
                resampler.push(&samples, &mut made).map_err(fail)?;
                write(&mut made, &mut block)?;
                at += n;
            }
            resampler.finish(&mut made).map_err(fail)?;
            write(&mut made, &mut block)?;
            out.flush()
        })?;
        Source::open(&path)
    }
}

/// A file that is no audio the app can read (any more).
fn unreadable() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

/// The `fmt ` chunk of float samples.
fn float_fmt(channels: usize, rate: u32, coding: Coding) -> Vec<u8> {
    let frame = channels * coding.bytes();
    let mut fmt = Vec::with_capacity(16);
    fmt.extend(3u16.to_le_bytes());
    fmt.extend((channels as u16).to_le_bytes());
    fmt.extend(rate.to_le_bytes());
    fmt.extend((rate * frame as u32).to_le_bytes());
    fmt.extend((frame as u16).to_le_bytes());
    fmt.extend((coding.bytes() as u16 * 8).to_le_bytes());
    fmt
}

/// The header of a WAV of `frames` frames. A WAV's sizes are 32 bits: a
/// longer file would have a header that does not cover it.
fn header(fmt: &[u8], frames: i64) -> io::Result<Vec<u8>> {
    let len = frames * fmt_u16(fmt, 12);
    let around = 20 + fmt.len() as i64 + 2;
    if len > i64::from(u32::MAX) - around {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(wav_header(fmt, len))
}

/// A folder for the files made on the way, gone with them once dropped.
struct Folder(PathBuf);

impl Folder {
    fn new() -> io::Result<Folder> {
        let path = std::env::temp_dir().join(format!("vocara-export-{}", new_id()));
        fs::create_dir(&path)?;
        Ok(Folder(path))
    }

    fn file(&self) -> String {
        let path = self.0.join(format!("{}.wav", new_id()));
        path.to_string_lossy().into_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The engine's decode of `path` into a WAV at `out`, as an import makes one.
pub(crate) fn transcode(path: &str, out: &str) -> io::Result<()> {
    match crate::engine::punch_wav(path, path, 0, ENGINE_RATE, out) {
        Ok(frames) if frames > 0 => Ok(()),
        _ => Err(unreadable()),
    }
}

/// Writes what a lane of `clips` (in the lane's order, each stacked over the
/// ones before it) plays to `dest`, exact to the sample.
///
/// Fails with [`io::ErrorKind::InvalidData`] where a clip's file is no audio
/// it can read, and with [`io::ErrorKind::FileTooLarge`] where the lane is
/// longer than one WAV holds.
pub(crate) fn write_lane(clips: &[LaneClip], dest: &Path, decode: &Transcode) -> io::Result<()> {
    let folder = Folder::new()?;
    let mut sources = Vec::with_capacity(clips.len());
    for clip in clips {
        let source = match Source::open(&clip.path) {
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                let wav = folder.file();
                decode(&clip.path, &wav)?;
                Source::open(&wav)?
            }
            opened => opened?,
        };
        sources.push(source);
    }
    let rate = sources
        .iter()
        .map(|s| s.rate)
        .max()
        .ok_or_else(unreadable)?;
    let whole = |s: &Source| s.rate != rate || !matches!(s.coding, Coding::I32 | Coding::F64);
    let single = sources.iter().all(whole);
    let sources: Vec<Source> = sources
        .into_iter()
        .map(|s| match s.rate == rate {
            true => Ok(s),
            false => s.at_rate(rate, &folder),
        })
        .collect::<io::Result<_>>()?;

    let first = &sources[0];
    let alike = sources
        .iter()
        .all(|s| compatible_for_merge(&first.wav, &s.wav));
    let (fmt, coding, channels) = if alike {
        (first.wav.fmt.clone(), first.coding, first.channels)
    } else {
        // A float holds every integer sample of 24 bits, and of fewer.
        let coding = if single { Coding::F32 } else { Coding::F64 };
        let channels = sources.iter().map(|s| s.channels).max().unwrap_or(1);
        (float_fmt(channels, rate, coding), coding, channels)
    };

    // In frames from the lane's first one, each clip as long as its file
    // is: its length in whole milliseconds left a gap, or a few frames of it
    // under the clip that follows.
    let heard = || clips.iter().zip(&sources).filter(|(_, s)| s.frames > 0);
    let origin = heard().map(|(c, _)| c.start_ms).min().unwrap_or(0);
    let spans: Vec<(i64, i64)> = clips
        .iter()
        .zip(&sources)
        .map(|(c, s)| {
            let start = frames_at(c.start_ms - origin, i64::from(rate));
            (start, start + s.frames)
        })
        .collect();
    let mut visible = lane_visible_spans(&spans);
    visible.sort_by_key(|v| v.start_ms);
    let total = visible.last().map_or(0, |v| v.end_ms);

    let mut out = BufWriter::new(File::create(dest)?);
    out.write_all(&header(&fmt, total)?)?;
    let mut writer = Writer {
        coding,
        channels,
        raw: alike,
        fade: CUT_FADE_FRAMES * i64::from(rate) / i64::from(ENGINE_RATE),
        out: &mut out,
    };
    let mut at = 0;
    for v in visible {
        let (start, end) = spans[v.clip];
        writer.silence(v.start_ms - at)?;
        writer.piece(
            &sources[v.clip],
            Piece {
                from: v.start_ms - start,
                len: v.end_ms - v.start_ms,
                fade_in: v.start_ms > start,
                fade_out: v.end_ms < end,
            },
        )?;
        at = v.end_ms;
    }
    if total * (coding.bytes() * channels) as i64 % 2 == 1 {
        out.write_all(&[0])?;
    }
    out.flush()
}

/// A stretch of a clip: `len` frames from its frame `from`, and which of its
/// ends are cuts, which fade.
#[derive(Clone, Copy)]
struct Piece {
    from: i64,
    len: i64,
    fade_in: bool,
    fade_out: bool,
}

impl Piece {
    /// The gain at its frame `at`, as [`vocara_engine::source::Cut`] has it,
    /// for a fade of `fade` frames.
    fn gain(self, at: i64, fade: i64) -> f64 {
        let fade = fade.min(self.len / 2).max(1) as f32;
        let mut gain = 1.0;
        if self.fade_in {
            gain *= fade_shape((at as f32 + 0.5) / fade);
        }
        if self.fade_out {
            gain *= fade_shape(((self.len - at) as f32 - 0.5) / fade);
        }
        f64::from(gain)
    }
}

/// The lane's samples on their way to the file.
struct Writer<'a> {
    coding: Coding,
    channels: usize,
    /// Whether the clips' samples are stored as the file's are.
    raw: bool,
    /// A cut's fade, in frames.
    fade: i64,
    out: &'a mut BufWriter<File>,
}

impl Writer<'_> {
    fn silence(&mut self, frames: i64) -> io::Result<()> {
        let mut block = Vec::new();
        let mut left = frames;
        while left > 0 {
            let n = left.min(BLOCK);
            block.clear();
            for _ in 0..n * self.channels as i64 {
                self.coding.write(0.0, &mut block);
            }
            self.out.write_all(&block)?;
            left -= n;
        }
        Ok(())
    }

    fn piece(&mut self, source: &Source, piece: Piece) -> io::Result<()> {
        let mut file = source.at(piece.from)?;
        let (mut block, mut made) = (Vec::new(), Vec::new());
        let mut at = 0;
        while at < piece.len {
            let n = BLOCK.min(piece.len - at);
            source.read(&mut file, n, &mut block)?;
            let fades = (piece.fade_in && at < self.fade)
                || (piece.fade_out && at + n > piece.len - self.fade);
            if self.raw && !fades {
                self.out.write_all(&block)?;
            } else {
                made.clear();
                let frames = block.chunks_exact(source.channels * source.coding.bytes());
                for (i, frame) in frames.enumerate() {
                    self.frame(
                        source,
                        frame,
                        piece.gain(at + i as i64, self.fade),
                        &mut made,
                    );
                }
                self.out.write_all(&made)?;
            }
            at += n;
        }
        Ok(())
    }

    /// Appends one of `source`'s frames to `made`, on the file's channels: a
    /// mono one on the first two, any other on as many as it has.
    fn frame(&self, source: &Source, frame: &[u8], gain: f64, made: &mut Vec<u8>) {
        let bytes = source.coding.bytes();
        for channel in 0..self.channels {
            let from = if source.channels == 1 && channel < 2 {
                0
            } else {
                channel
            };
            let sample = frame
                .get(from * bytes..(from + 1) * bytes)
                .map_or(0.0, |b| source.coding.read(b));
            self.coding.write(sample * gain, made);
        }
    }
}
